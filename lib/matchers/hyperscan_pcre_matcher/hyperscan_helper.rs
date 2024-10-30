// Copyright 2026 Everpure
// SPDX-License-Identifier: Apache-2.0

//! Hyperscan helper functions

use anyhow::{anyhow, bail, Result};
use hyperscan::Builder;
// Metrics ecosystem is not yet 1.0, so it may not be fully stable.
// it could be replaced with OTEL if needed (but OTEL is alpha)
use std::{collections::BTreeMap, io::Write};
use tracing::*;

use crate::MatchPatternMoniker;

use super::{DirectoryPath, PCREPatternMatcher};

/// Serialize hyperscan database for pattern set to file
///
/// WARNING: this currently only logs errors, and does not return them.
pub async fn serialize_hsdb_to_file(
    hyperscan_db: &hyperscan::prelude::BlockDatabase,
    hyperscan_db_dir: &DirectoryPath,
    serialized_filename: &String,
) -> Result<()> {
    let hyperscan_db_dirpath = std::path::Path::new(hyperscan_db_dir);
    if hyperscan_db_dirpath.is_dir() {
        match hyperscan_db.serialize() {
            Ok(serialized_buf) => {
                let hyperscan_db_filepath = hyperscan_db_dirpath.join(serialized_filename);
                let hyperscan_db_filepath_str = hyperscan_db_filepath
                    .to_str()
                    .unwrap_or("<error converting path to string>");

                match std::fs::File::create(&hyperscan_db_filepath) {
                    Ok(mut hyperscan_db_file) => {
                        if let Err(error) = hyperscan_db_file.write_all(&serialized_buf) {
                            error!(
                                %error, hyperscan_db_filepath = %hyperscan_db_filepath_str,
                                "error writing hyperscan database for pattern set into file",
                            );
                        } else {
                            return Ok(());
                        }
                    }
                    Err(error) => error!(
                        %error, hyperscan_db_filepath = %hyperscan_db_filepath_str,
                        "error creating file for hyperscan database for pattern set",
                    ),
                }
            }
            Err(error) => {
                error!(%error, "error serializing hyperscan database for pattern set")
            }
        }
    } else {
        error!(
            dir_path = %hyperscan_db_dir,
            "hyperscan database path is not a valid directory",
        );
    }
    bail!("error serializing hyperscan database for pattern set");
}

/// Deserialize hyperscan database for pattern set from file
///
/// WARNING: this currently only logs errors, and returns just a fixed error message.
pub async fn deserialize_hsdb_from_file(
    hyperscan_db_dir: &DirectoryPath,
    deserialized_filename: &String,
) -> Result<hyperscan::prelude::BlockDatabase> {
    let hyperscan_db_dirpath = std::path::Path::new(&hyperscan_db_dir);
    if hyperscan_db_dirpath.is_dir() {
        let hyperscan_db_filepath = hyperscan_db_dirpath.join(deserialized_filename);
        let hyperscan_db_filepath_str = hyperscan_db_filepath
            .to_str()
            .unwrap_or("<error converting path to string>");
        match std::fs::read(&hyperscan_db_filepath) {
            Ok(data) => {
                match hyperscan::SerializedDatabase::deserialize::<hyperscan::BlockMode>(&data) {
                    Ok(hyperscan_db) => {
                        return Ok(hyperscan_db);
                    }
                    Err(error) => error!(
                        %error, hyperscan_db_filepath = %hyperscan_db_filepath_str,
                        "error deserializing hyperscan database file for pattern set"
                    ),
                }
            }
            Err(error) => {
                if error.kind() != std::io::ErrorKind::NotFound {
                    error!(
                        %error, hyperscan_db_filepath = %hyperscan_db_filepath_str,
                        "error reading hyperscan database file for pattern set"
                    );
                } else {
                    warn!(
                        hyperscan_db_filepath = %hyperscan_db_filepath_str,
                        "hyperscan database file for pattern set not found"
                    );
                }
            }
        }
    } else {
        error!(
            dir_path = %hyperscan_db_dir,
            "hyperscan database path is not a valid directory",
        );
    }
    bail!("error deserializing hyperscan database for pattern set");
}

/// Build hyperscan database for pattern set
///
/// it will try its best to build, so if any pattern fails to compile, it will
/// be removed from the pattern set, and the rest of the patterns will be retried.  
/// In case of the above situation, it will return a boolean indicating that
/// *some* errors were found while building the database.
///
/// WARNING: patterns that fail to compile are removed from the pattern set!
pub fn build_hyperscan_database(
    pcre_pattern_matchers: &mut BTreeMap<MatchPatternMoniker, PCREPatternMatcher>,
) -> Result<hyperscan::prelude::BlockDatabase> {
    let db_result = loop {
        let mut hs_patterns: Vec<hyperscan::Pattern> = vec![];
        // pattern_id and moniker will always be in sync as it is a BTreeMap
        for (pattern_id, (_, pattern_matcher)) in pcre_pattern_matchers.iter().enumerate() {
            // currently, this never returns an Err
            let mut hs_pattern =
                hyperscan::Pattern::new(pattern_matcher.pcre_regex.as_str()).unwrap();
            hs_pattern.id = Some(pattern_id);
            hs_pattern.flags = hyperscan::PatternFlags::MULTILINE;
            hs_patterns.push(hs_pattern);
        }
        if hs_patterns.is_empty() {
            error!("no valid patterns found in pattern set");
            break None;
        }

        let db_res: Result<hyperscan::prelude::Database<hyperscan::BlockMode>, hyperscan::Error> =
            hyperscan::Patterns::from_iter(hs_patterns.into_iter()).build();
        match db_res {
            Ok(db) => {
                break Some(db);
            }
            Err(error) => match error {
                hyperscan::Error::Hyperscan(error) => match error {
                    hyperscan::HsError::CompileError(error) => match error.expression() {
                        Some(hs_pattern_id) => {
                            let moniker = pcre_pattern_matchers.keys().nth(hs_pattern_id).unwrap();
                            error!(
                                pattern = %moniker,
                                regex = %pcre_pattern_matchers[moniker].pcre_regex.as_str(),
                                %error,
                                "error compiling pattern with hyperscan. \
                                skipping pattern and retrying rest of the patterns"
                            );
                            pcre_pattern_matchers.remove(&moniker.clone());
                        }
                        None => {
                            error!(%error, "error building hyperscan database for pattern set");
                            break None;
                        }
                    },
                    _ => {
                        error!(%error, "error building hyperscan database for pattern set");
                        break None;
                    }
                },
                _ => {
                    error!(%error, "error building hyperscan database for pattern set");
                    break None;
                }
            },
        }
    };
    db_result
        .map(|db| db)
        .ok_or_else(|| anyhow!("error building hyperscan database for pattern set"))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::{
        super::{pcre_pattern_matcher::tests::test_pcre_pattern_matcher, *},
        *,
    };
    use rstest::*;
    use std::sync::Arc;

    #[fixture]
    pub fn test_pcre_pattern_matchers_map(
        test_pcre_pattern_matcher: PCREPatternMatcher,
    ) -> BTreeMap<MatchPatternMoniker, PCREPatternMatcher> {
        let mut pcre_pattern_matchers = BTreeMap::new();
        pcre_pattern_matchers.insert(
            Arc::new("test_pattern_1".to_string()),
            test_pcre_pattern_matcher,
        );
        pcre_pattern_matchers
    }

    #[rstest]
    #[tokio::test]
    async fn hyperscan_db_build_serde(
        mut test_pcre_pattern_matchers_map: BTreeMap<MatchPatternMoniker, PCREPatternMatcher>,
    ) -> Result<()> {
        let original_len = test_pcre_pattern_matchers_map.len();
        let hyperscan_db = build_hyperscan_database(&mut test_pcre_pattern_matchers_map)?;
        assert_eq!(original_len, test_pcre_pattern_matchers_map.len());

        let crc32_checksum = crc32_checksum_for_patterns(&test_pcre_pattern_matchers_map, "test");
        let file_name = format!("cdp-hs-{}", crc32_checksum);
        let temp_dir = tempfile::tempdir()?;
        let temp_dir_path = String::from(temp_dir.path().to_str().unwrap());

        serialize_hsdb_to_file(&hyperscan_db, &temp_dir_path, &file_name).await?;

        let deserialized_hyperscan_db =
            deserialize_hsdb_from_file(&temp_dir_path, &file_name).await?;

        assert_eq!(
            deserialized_hyperscan_db.serialize().unwrap()[..],
            hyperscan_db.serialize().unwrap()[..]
        );

        Ok(())
    }
}
