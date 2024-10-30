// Copyright 2026 Everpure
// SPDX-License-Identifier: Apache-2.0

//! setup outputs

use crate::config::OutputType;
use quick_query::{
    outputs::{DynamicProtoFaker, FakeWriter, SQLiteWriter, SerializerWriter, StaticProtoFaker},
    GenericWriterMessage,
};
use std::collections::HashMap;
use tokio::sync::mpsc;
use tokio_util::task::TaskTracker;
use tracing::*;

pub async fn setup_outputs(
    outputs: &HashMap<String, OutputType>,
    patterns_set_writers_vecs: &mut HashMap<String, Vec<mpsc::Sender<GenericWriterMessage>>>,
    tracker: &TaskTracker,
    start_span: &Span,
) {
    info!("setting up outputs");
    for (_output_name, output) in outputs {
        match output {
            OutputType::SerializerOutputType {
                tables_filepath,
                values_filepath,
                from_pattern_sets,
                matcher_to_output_chan_size,
            } => {
                async {
                    info!("setting up output");
                    let (tx, rx) = mpsc::channel(*matcher_to_output_chan_size);
                    let mut writer =
                        match SerializerWriter::new(tables_filepath, values_filepath, rx).await {
                            Ok(writer) => writer,
                            Err(error) => {
                                error!(%error, "fatal error in serializer writer setup");
                                return;
                            }
                        };
                    if from_pattern_sets.len() > 0 {
                        for match_pattern_set in from_pattern_sets {
                            if let Some(patterns_set_writers_vec) =
                                patterns_set_writers_vecs.get_mut(match_pattern_set)
                            {
                                patterns_set_writers_vec.push(tx.clone());
                            } else {
                                error!(pattern_set = %match_pattern_set,
                                    "pattern set specified in output configuration not found \
                                    in pattern sets in matcher");
                            }
                        }
                    } else {
                        for (_, writers) in patterns_set_writers_vecs.iter_mut() {
                            writers.push(tx.clone());
                        }
                    }

                    let tables_filepath = tables_filepath.clone();
                    let values_filepath = values_filepath.clone();
                    tracker.spawn(
                        async move {
                            writer.write_captured_data().await;
                            warn!("writer has stopped. any further data sent will be discarded");
                        }
                        .instrument(
                            error_span!(parent: start_span, "output", typ = "Serializer",
                                tables_file = %tables_filepath, values_file = %values_filepath
                            ),
                        ),
                    );
                    info!("output setup completed");
                }
                .instrument(error_span!("output_setup",
                    typ = %output, tables_file = %tables_filepath, values_file = %values_filepath
                ))
                .await
            }
            OutputType::SQLiteWriterOutputType {
                db_filepath,
                from_pattern_sets,
                wal,
                matcher_to_output_chan_size,
            } => {
                async {
                    info!("setting up output");
                    let (tx, rx) = mpsc::channel(*matcher_to_output_chan_size);
                    let mut writer = match SQLiteWriter::new(db_filepath, *wal, rx).await {
                        Ok(writer) => writer,
                        Err(error) => {
                            error!(%error, "fatal error in SQLite writer setup");
                            return;
                        }
                    };
                    if from_pattern_sets.len() > 0 {
                        for match_pattern_set in from_pattern_sets {
                            if let Some(patterns_set_writers_vec) =
                                patterns_set_writers_vecs.get_mut(match_pattern_set)
                            {
                                patterns_set_writers_vec.push(tx.clone());
                            } else {
                                error!(pattern_set = %match_pattern_set, output = %output,
                                    "pattern set specified in output configuration not found \
                                    in pattern sets in matcher");
                            }
                        }
                    } else {
                        for (_, writers) in patterns_set_writers_vecs.iter_mut() {
                            writers.push(tx.clone());
                        }
                    }

                    let db = db_filepath.clone();
                    tracker.spawn(
                        async move {
                            writer.write_captured_data().await;
                            warn!("writer has stopped. any further data sent will be discarded");
                        }
                        .instrument(error_span!(parent: start_span, "output", typ = "SQLite", %db)),
                    );
                    info!("output setup completed");
                }
                .instrument(error_span!("output_setup",
                    typ = %output, db = %db_filepath
                ))
                .await
            }
            OutputType::FakeWriterOutputType {
                matcher_to_output_chan_size,
            } => {
                async {
                    info!("setting up output");
                    let (tx, rx) = mpsc::channel(*matcher_to_output_chan_size);
                    let mut writer = FakeWriter::new(rx);
                    for (_, writers) in patterns_set_writers_vecs.iter_mut() {
                        writers.push(tx.clone());
                    }
                    tracker.spawn(
                        async move {
                            writer.write_captured_data().await;
                            warn!("writer has stopped. any further data sent will be discarded");
                        }
                        .instrument(error_span!(parent: start_span, "output", typ = "Faker")),
                    );
                    info!("output setup completed");
                }
                .instrument(error_span!("output_setup", typ = %output))
                .await
            }
            OutputType::DynamicProtoFakerOutputType {
                protobuf_dir,
                use_existing_proto_files,
                generate_summary,
                from_pattern_sets,
                matcher_to_output_chan_size,
            } => {
                async {
                    info!("setting up output");
                    let (tx, rx) = mpsc::channel(*matcher_to_output_chan_size);
                    let use_existing_proto_files = *use_existing_proto_files;
                    let generate_summary = generate_summary.clone();
                    let mut writer = match DynamicProtoFaker::new(
                        protobuf_dir,
                        use_existing_proto_files,
                        generate_summary,
                        rx,
                    )
                    .await
                    {
                        Ok(writer) => writer,
                        Err(error) => {
                            error!(%error, "fatal error in DynamicProtoFaker writer setup");
                            return;
                        }
                    };
                    if from_pattern_sets.len() > 0 {
                        for match_pattern_set in from_pattern_sets {
                            if let Some(patterns_set_writers_vec) =
                                patterns_set_writers_vecs.get_mut(match_pattern_set)
                            {
                                patterns_set_writers_vec.push(tx.clone());
                            } else {
                                error!(pattern_set = %match_pattern_set, output = %output,
                                    "pattern set specified in output configuration not found \
                                    in pattern sets in matcher");
                            }
                        }
                    } else {
                        for (_, writers) in patterns_set_writers_vecs.iter_mut() {
                            writers.push(tx.clone());
                        }
                    }

                    tracker.spawn(
                        async move {
                            writer.write_captured_data().await;
                            warn!("writer has stopped. any further data sent will be discarded");
                        }
                        .instrument(
                            error_span!(parent: start_span, "output", typ = "DynProtoFaker"),
                        ),
                    );
                    info!("output setup completed");
                }
                .instrument(error_span!("output_setup", typ = %output))
                .await
            }
            OutputType::StaticProtoFakerOutputType {
                from_pattern_sets,
                matcher_to_output_chan_size,
            } => {
                async {
                    info!("setting up output");
                    let (tx, rx) = mpsc::channel(*matcher_to_output_chan_size);
                    let mut writer = match StaticProtoFaker::new(rx).await {
                        Ok(writer) => writer,
                        Err(error) => {
                            error!(%error, "fatal error in StaticProtoFaker writer setup");
                            return;
                        }
                    };
                    if from_pattern_sets.len() > 0 {
                        for match_pattern_set in from_pattern_sets {
                            if let Some(patterns_set_writers_vec) =
                                patterns_set_writers_vecs.get_mut(match_pattern_set)
                            {
                                patterns_set_writers_vec.push(tx.clone());
                            } else {
                                error!(pattern_set = %match_pattern_set, output = %output,
                                    "pattern set specified in output configuration not found \
                                    in pattern sets in matcher");
                            }
                        }
                    } else {
                        for (_, writers) in patterns_set_writers_vecs.iter_mut() {
                            writers.push(tx.clone());
                        }
                    }

                    tracker.spawn(
                        async move {
                            writer.write_captured_data().await;
                            warn!("writer has stopped. any further data sent will be discarded");
                        }
                        .instrument(
                            error_span!(parent: start_span, "output", typ = "StaticProtoFaker"),
                        ),
                    );
                    info!("output setup completed");
                }
                .instrument(error_span!("output_setup", typ = %output))
                .await
            }
        }
    }
}
