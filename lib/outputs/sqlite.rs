// Copyright 2026 Everpure
// SPDX-License-Identifier: Apache-2.0

//! this module implements sqlite writer

use anyhow::{bail, Context, Result};
use sqlx::{
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqliteSynchronous},
    Connection, Execute, Executor, SqliteConnection,
};
use std::collections::HashMap;
use strum::Display;
use tokio::sync::mpsc;
use tracing::*;

use crate::{
    CaptureGroupDatatype, CapturedGroupValue, GenericWriterMessage, MatchPatternCaptureGroups,
    MatchPatternMoniker,
};

/// Supported SQLite data types (storage classes).
/// refer https://www.sqlite.org/datatype3.html
#[derive(Debug, Display)]
enum SQLiteDataType {
    Text,
    Integer,
    Real,
    #[allow(unused)]
    Blob,
}

/// SQLiteWriter is a writer that writes the captured data to a SQLite database.
pub struct SQLiteWriter {
    /// The SQLite connection
    conn: SqliteConnection,
    /// table name -> insert statement  
    /// prepared statements are cached by SQLx,
    /// so we just need to save the built insert statements
    insert_statements: HashMap<String, String>,
    message_receiver: mpsc::Receiver<GenericWriterMessage>,
}

impl From<CaptureGroupDatatype> for SQLiteDataType {
    fn from(datatype: CaptureGroupDatatype) -> Self {
        match datatype {
            CaptureGroupDatatype::String => SQLiteDataType::Text,
            // WARN, TODO: This should be an integer, but there's the risk of failure to parse
            CaptureGroupDatatype::TimestampIso => SQLiteDataType::Text,
            CaptureGroupDatatype::TimestampSyslog => SQLiteDataType::Text,
            CaptureGroupDatatype::TimestampClf => SQLiteDataType::Text,
            CaptureGroupDatatype::Integer => SQLiteDataType::Integer,
            CaptureGroupDatatype::Boolean => SQLiteDataType::Integer,
            // since u64::MAX = 18446744073709551615 (only fits in REAL) (https://github.com/launchbadge/sqlx/issues/499)
            CaptureGroupDatatype::UnsignedInteger => SQLiteDataType::Real,
            CaptureGroupDatatype::Double => SQLiteDataType::Real,
        }
    }
}

impl SQLiteWriter {
    /// Create a new instance of the SQLiteWriter
    pub async fn new(
        db_filepath: &str,
        wal_enabled: bool,
        message_receiver: mpsc::Receiver<GenericWriterMessage>,
    ) -> Result<Self> {
        let journal_mode = if wal_enabled {
            SqliteJournalMode::Wal
        } else {
            SqliteJournalMode::Memory
        };
        let conn_options = SqliteConnectOptions::new()
            .create_if_missing(true)
            .filename(db_filepath)
            .optimize_on_close(true, None)
            .synchronous(SqliteSynchronous::Normal)
            .journal_mode(journal_mode)
            .statement_cache_capacity(11000); // 11k prepared statements (for large pattern sets)

        let conn = SqliteConnection::connect_with(&conn_options)
            .await
            .context("Error connecting to SQLite database")?;

        Ok(Self {
            conn,
            insert_statements: HashMap::new(),
            message_receiver,
        })
    }

    /// Create a new table in the SQLite database
    ///
    /// TODO: SQL sanitization needs to be done
    async fn create_table(
        &mut self,
        match_pattern_moniker: &MatchPatternMoniker,
        capture_groups: &MatchPatternCaptureGroups,
    ) -> Result<()> {
        let table_name = &match_pattern_moniker;
        let expected_length_of_query_string = 30 // the query language part
            + 70 // the table name (in most cases, a hash based key)
            + capture_groups.len() * 10; // a pretty vague assumption of the columnname-datatype pair length
        let mut create_table_query = String::with_capacity(expected_length_of_query_string);

        create_table_query.push_str("CREATE TABLE IF NOT EXISTS ");
        create_table_query.push_str(table_name);
        create_table_query.push_str(" (");
        create_table_query.push_str(r#""origin" string"#);
        capture_groups.iter().for_each(|capture| {
            create_table_query.push_str(r#", ""#);
            create_table_query.push_str(&capture.name);
            create_table_query.push_str(r#"" "#);
            create_table_query.push_str(&SQLiteDataType::from(capture.data_type).to_string());
        });
        create_table_query.push_str(r#")"#);
        // Example query created by above code:
        // CREATE TABLE IF NOT EXISTS table_81ec9a6b92f1ab4d09353a3654bea27139329d6e2922d6fadaa653651c6df796 ("origin" string, "v0" int)

        if let Err(error) = self.conn.execute(create_table_query.as_str()).await {
            error!(%error, %table_name, query = %create_table_query, "error creating table");
            bail!("error creating table");
        }
        Ok(())
    }

    async fn build_insert_statement(
        &mut self,
        match_pattern_moniker: &MatchPatternMoniker,
        capture_groups: &MatchPatternCaptureGroups,
    ) -> String {
        let table_name = &match_pattern_moniker;
        let expected_length_of_query_string = 21 // the query language part
            + 70 // the table name (in most cases, a hash based key)
            + capture_groups.len() * 3; // just `?, `
        let mut insert_statement = String::with_capacity(expected_length_of_query_string);

        insert_statement.push_str("INSERT INTO ");
        insert_statement.push_str(table_name);
        insert_statement.push_str(" VALUES (?"); // `?` for `origin`
        capture_groups
            .iter()
            .for_each(|_| insert_statement.push_str(", ?"));
        insert_statement.push_str(")");
        // Example query created by above code:
        // INSERT INTO table_b63ef78bea5c1a009bc436400ada2c4e9667a0bc93edf646779b878dfdb4ea54 VALUES (?, ?)

        insert_statement
    }

    pub async fn write_captured_data(&mut self) {
        info!("writing captured data");
        warn!(
            "the transaction writing data into the DB \
            will not be committed until the writer stops"
        );

        if let Err(error) = self.conn.execute("BEGIN").await {
            error!(%error, "error starting transaction");
        }
        info!("transaction started");

        let self_obj = &mut *scopeguard::guard(self, |self_obj| {
            // this is going to block on the current thread and drive future to completion
            tokio::task::block_in_place(|| {
                futures::executor::block_on(async {
                    if let Err(error) = self_obj.conn.execute("COMMIT").await {
                        error!(%error, "error committing transaction");
                    }
                    info!("transaction committed");
                });
            });
        });

        // let transaction = self.conn.begin().await?;

        while let Some(message) = self_obj.message_receiver.recv().await {
            for (match_pattern_moniker, rows) in message.captured_data.iter() {
                let match_pattern_capture_groups = message
                    .match_pattern_schemas
                    .get(match_pattern_moniker)
                    .unwrap(); // the message sender should ensure that this is present
                let insert_statement = self_obj
                    .insert_statements
                    .get(match_pattern_moniker.as_ref());
                let insert_statement = match insert_statement {
                    Some(insert_statement) => insert_statement,
                    None => {
                        if let Err(_) = self_obj
                            .create_table(match_pattern_moniker, match_pattern_capture_groups)
                            .await
                        {
                            warn!(table_name = %match_pattern_moniker,
                                "skipping writing captured data for table");
                            continue;
                        }
                        let insert_statement = self_obj
                            .build_insert_statement(
                                match_pattern_moniker,
                                match_pattern_capture_groups,
                            )
                            .await;
                        self_obj
                            .insert_statements
                            .insert(match_pattern_moniker.to_string(), insert_statement);
                        self_obj
                            .insert_statements
                            .get(match_pattern_moniker.as_ref())
                            .unwrap()
                    }
                };

                // TODO: the error messages when parsing fails are not informative
                // enough as they don't mention which specific schema key, log line,
                // line number, filename, etc. They only mention table name and value.
                for row in rows {
                    // this is automatically cached by SQLx
                    let mut query = sqlx::query(insert_statement);
                    query = query.bind::<&String>(message.metadata_origin.as_ref());
                    for cell in row.iter().zip(match_pattern_capture_groups.iter()) {
                        let (captured_value, capture_group) = cell;
                        match capture_group.data_type {
                            CaptureGroupDatatype::String |
                            // This could be an integer, but there's the risk of failure to parse
                            // So, we are using TEXT for now
                            CaptureGroupDatatype::TimestampIso |
                            CaptureGroupDatatype::TimestampSyslog |
                            CaptureGroupDatatype::TimestampClf
                            => {
                                let s = match captured_value {
                                    CapturedGroupValue::String(s) => s.as_ref(),
                                    CapturedGroupValue::ArcRefString(s) => s.as_ref(),
                                    CapturedGroupValue::None => {
                                        query = query.bind::<Option<String>>(None);
                                        continue;
                                    },
                                };
                                query = query.bind(s);
                            },
                            // We can parse all integer types as will be parsed as i64.
                            // Refer https://docs.rs/sqlx/latest/sqlx/sqlite/types/index.html
                            // Refer https://github.com/launchbadge/sqlx/issues/499
                            CaptureGroupDatatype::UnsignedInteger => {
                                let s = match captured_value {
                                    CapturedGroupValue::String(s) => s.as_ref(),
                                    CapturedGroupValue::ArcRefString(s) => s.as_ref(),
                                    CapturedGroupValue::None => {
                                        query = query.bind::<Option<f64>>(None);
                                        continue;
                                    },
                                };
                                let parsed = if s.starts_with("0x") || s.starts_with("0X") {
                                    u64::from_str_radix(&s[2..], 16)
                                } else if s.starts_with("0o") || s.starts_with("0O") {
                                    u64::from_str_radix(&s[2..], 8)
                                } else if s.starts_with("0b") || s.starts_with("0B") {
                                    u64::from_str_radix(&s[2..], 2)
                                } else {
                                    s.parse::<u64>()
                                };
                                match parsed {
                                    Ok(i) => query = query.bind(i as f64),
                                    Err(error) => {
                                        error!(
                                            pattern = %match_pattern_moniker,
                                            capture_group = %capture_group.name,
                                            value = %s,
                                            %error,
                                            "error parsing captured value as UNSIGNED INTEGER in pattern"
                                        );
                                        query = query.bind::<Option<f64>>(None);
                                    }
                                }
                            },
                            CaptureGroupDatatype::Integer => {
                                let s = match captured_value {
                                    CapturedGroupValue::String(s) => s.as_ref(),
                                    CapturedGroupValue::ArcRefString(s) => s.as_ref(),
                                    CapturedGroupValue::None => {
                                        query = query.bind::<Option<f64>>(None);
                                        continue;
                                    },
                                };
                                match s.parse::<i64>() {
                                    Ok(i) => query = query.bind(i),
                                    Err(error) => {
                                        error!(
                                            pattern = %match_pattern_moniker,
                                            capture_group = %capture_group.name,
                                            value = %s,
                                            %error,
                                            "error parsing captured value as INTEGER in pattern"
                                        );
                                        query = query.bind::<Option<i64>>(None);
                                    }
                                }
                            },
                            CaptureGroupDatatype::Double => {
                                let s = match captured_value {
                                    CapturedGroupValue::String(s) => s.as_ref(),
                                    CapturedGroupValue::ArcRefString(s) => s.as_ref(),
                                    CapturedGroupValue::None => {
                                        query = query.bind::<Option<f64>>(None);
                                        continue;
                                    },
                                };
                                match s.parse::<f64>() {
                                    Ok(f) => query = query.bind(f),
                                    Err(error) => {
                                        error!(
                                            pattern = %match_pattern_moniker,
                                            capture_group = %capture_group.name,
                                            value = %s,
                                            %error,
                                            "error parsing captured value as REAL in pattern"
                                        );
                                        query = query.bind::<Option<f64>>(None);
                                    }
                                }
                            },
                            CaptureGroupDatatype::Boolean => {
                                let s = match captured_value {
                                    CapturedGroupValue::String(s) => s.as_ref(),
                                    CapturedGroupValue::ArcRefString(s) => s.as_ref(),
                                    CapturedGroupValue::None => {
                                        query = query.bind::<Option<bool>>(None);
                                        continue;
                                    },
                                };
                                if s == "1" || s.eq_ignore_ascii_case("true") {
                                    query = query.bind(true);
                                } else if s == "0" || s.eq_ignore_ascii_case("false") {
                                    query = query.bind(false);
                                } else {
                                    error!(
                                        pattern = %match_pattern_moniker,
                                        capture_group = %capture_group.name,
                                        value = %s,
                                        "error parsing captured value as BOOLEAN in pattern"
                                    );
                                    query = query.bind::<Option<bool>>(None);
                                }
                            },
                        }
                    }
                    let query_sql = query.sql();
                    let result = query.execute(&mut self_obj.conn).await;
                    match result {
                        Ok(_) => {}
                        Err(error) => {
                            error!(%query_sql, %error, "error writing captured data to DB");
                        }
                    }
                }
            }
        }
        info!("no more data to write. stopping writer. committing transaction");
        // transaction.commit().await?;
    }
}
