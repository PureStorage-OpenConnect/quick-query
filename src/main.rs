// Copyright 2026 Everpure
// SPDX-License-Identifier: Apache-2.0

//! Quick Query (QQ) is a high performance, high throughput, and low latency
//! data processor that uses Hyperscan and PCRE for regex matching.
//!
//! References:
//! - [select in tokio (info on cancellation safety)](https://docs.rs/tokio/latest/tokio/macro.select.html)
//!
//! WARNINGS:
//! - make sure you don't use a metrics exporter that clears state at some point (resetting counters, etc.)
//!   refer https://github.com/metrics-rs/metrics/issues/314

mod config;
mod logging;
mod metrics_exporters;
mod setup;

use ::log::{error as log_error, info as log_info, warn as log_warn};
use anyhow::{anyhow, bail, Context, Result};
use clap::Parser as _;
use config::{MetricsType, ProcessMetrics};
// Metrics ecosystem is not yet 1.0, so it may not be fully stable.
// it could be replaced with OTEL if needed (but OTEL is alpha)
use metrics::{counter, describe_counter};
use opentelemetry_sdk::{logs::LoggerProvider, trace::TracerProvider};
use quick_query::{
    input_transformers::BufferedInputInputTransformer,
    matchers::{HyperscanDBSerde, HyperscanPCREMatcher, PCREPatternMatcher},
    CaptureGroupDatatype, GenericWriterMessage, MatchPatternSetMoniker,
};
use std::{
    collections::{BTreeMap, HashMap},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, OnceLock,
    },
    time::Duration,
};
use tokio::{runtime, sync::mpsc};
use tokio_util::{sync::CancellationToken, task::TaskTracker};
use tracing::*;
use tub::Pool;
use uuid::Uuid;

const QQ_VERSION: &str = env!("CARGO_PKG_VERSION");
const FORCE_ABORT_TIMEOUT_SECS: u64 = 180;

/// 2 should be enough for handling panics and SIGINT
const BACKGROUND_RUNTIME_WORKER_THREADS: usize = 2;

static RUN_ID: once_cell::sync::OnceCell<String> = once_cell::sync::OnceCell::new();
static INSTANCE_NAME: once_cell::sync::OnceCell<String> = once_cell::sync::OnceCell::new();

static GLOBAL_OTEL_SDK_TRACER_PROVIDER: OnceLock<TracerProvider> = OnceLock::new();
static GLOBAL_OTEL_SDK_LOGGER_PROVIDER: OnceLock<LoggerProvider> = OnceLock::new();

/// Adds instance info (id and name) to a span,
/// if they (`RUN_ID` and `INSTANCE_NAME`) have been set.
///
/// NOTE: This requires the fields `run_id` and `instance_name`
/// to have already been set in the span (you can set it `field::Empty`)
///
/// ## Example
///
/// ```
/// let span = add_instance_info!(error_span!(
///     "QQ",
///     run_id = field::Empty,
///     instance_name = field::Empty
/// ))
/// ```
macro_rules! add_instance_info {
    ($span:expr) => {{
        let span = $span;
        if let Some(run_id) = RUN_ID.get() {
            span.record("run_id", &run_id);
        }
        if let Some(instance_name) = INSTANCE_NAME.get() {
            span.record("instance_name", &instance_name);
            // if we're showing instance_name and run_id, also show version
            span.record("version", QQ_VERSION);
        }

        span
    }};
}

async fn setup_process_metrics_collector(
    qq_config_process_metrics: &ProcessMetrics,
    start_span: &Span,
) {
    if let ProcessMetrics::Enabled { interval_secs } = qq_config_process_metrics {
        let interval_secs = *interval_secs;
        tokio::spawn(
            async move {
                describe_counter!("qq.heartbeat", "heartbeat counter");
                let heartbeat_counter = counter!("qq.heartbeat");
                heartbeat_counter.absolute(0);

                info!(%interval_secs, state = "started",
                "emmitting heartbeat and collecting process metrics");
                let process_metrics_collector = metrics_process::Collector::new("qq.");
                process_metrics_collector.describe();

                loop {
                    heartbeat_counter.increment(1);
                    process_metrics_collector.collect();
                    debug!("collected process metrics");
                    tokio::time::sleep(Duration::from_secs(interval_secs)).await;
                }
            }
            .instrument(error_span!(
                parent: start_span,
                "process_metrics_collector",
                run_id = field::Empty,
                instance_name = field::Empty
            )),
        );
    } else {
        info!(state = "disabled", "process metrics collection is disabled");
    }
}

async fn setup_hyperscan_pcre_matcher(
    matcher: &mut HyperscanPCREMatcher,
    hyperscan_db_dir: &str,
    patterns_sets_in_config: HashMap<MatchPatternSetMoniker, Vec<config::PatternInfo>>,
    max_concurrent_pattern_compilation_tasks: usize,
) {
    info!(%max_concurrent_pattern_compilation_tasks, "processing patterns (build regexes with PCRE)");

    // vec of names of all patterns sets
    let default_match_with_pattern_sets: Vec<String> =
        patterns_sets_in_config.keys().cloned().collect();
    matcher.set_default_match_with_pattern_sets(default_match_with_pattern_sets);

    // a pool of tokens that can be used to control the number of concurrent "match" tasks
    let concurrent_compile_tasks_pool =
        Pool::from_copy(max_concurrent_pattern_compilation_tasks, ());

    // tasks are spawned within this scope, since the match_task closure uses captured variables
    // that live only as long as this function
    let mut compile_tasks_set =
        unsafe { async_scoped::Scope::create(async_scoped::spawner::use_tokio::Tokio) };

    let matcher = &matcher;
    let compile_patternset_task_func = |pattern_set_name: String,
                                        pattern_infos: Vec<config::PatternInfo>,
                                        task_token| async move {
        // task_token releases the token when dropped (at the end of scope i.e. this function)
        let _task_token = task_token;

        let process_pattern_set_span = error_span!("process_pattern_set",
                    pattern_set = %pattern_set_name);
        let _process_pattern_set_span_guard: span::Entered = process_pattern_set_span.enter();
        let mut pcre_pattern_matchers = BTreeMap::new();
        for pattern_info in pattern_infos {
            let process_pattern_span =
                error_span!("process_pattern", pattern_key = %pattern_info.moniker);
            let _process_pattern_span_guard: span::Entered = process_pattern_span.enter();
            if pattern_info.search_strategy != config::SearchStrategy::Re {
                warn!("skipping pattern due to unsupported search strategy");
                continue;
            }
            let mut capture_groups_data_types_map: HashMap<String, CaptureGroupDatatype> =
                HashMap::new();
            for (capture_group_name, data_type) in pattern_info.schema.iter() {
                capture_groups_data_types_map
                    .insert(capture_group_name.clone(), (*data_type).into());
            }
            if let Ok(pcre_pattern_matcher) =
                PCREPatternMatcher::new(&pattern_info.search, &capture_groups_data_types_map)
            {
                pcre_pattern_matchers.insert(
                    Arc::new(pattern_info.moniker.to_string()),
                    pcre_pattern_matcher,
                );
            } else {
                warn!("skipping pattern due to errors in building regex");
            }
        }
        debug!(patterns_len = %pcre_pattern_matchers.len(), "compiled patterns in pattern set");
        // we ignore error for now, as we're logging internally
        let _ = matcher
            .add_pattern_set(
                pattern_set_name,
                pcre_pattern_matchers,
                HyperscanDBSerde::Enabled(hyperscan_db_dir.to_string(), QQ_VERSION.to_string()),
                HyperscanDBSerde::Enabled(hyperscan_db_dir.to_string(), QQ_VERSION.to_string()),
            )
            .await;
    };

    for (pattern_set_name, pattern_infos) in patterns_sets_in_config {
        let task_token = concurrent_compile_tasks_pool.acquire().await;
        compile_tasks_set.spawn(compile_patternset_task_func(
            pattern_set_name,
            pattern_infos,
            task_token,
        ));
    }
    compile_tasks_set.collect().await;

    let total_patterns = matcher
        .patterns()
        .iter()
        .map(|v| v.value().len())
        .sum::<usize>();
    info!(total_pattern_sets = %matcher.patterns().len(), total_patterns, "processing patterns completed");
}

// The issue_shutdown function cancels all tasks and closes the tracker.
// It also forcefully aborts the process after a timeout.
fn issue_shutdown(
    cancel_token: &CancellationToken,
    tracker: &TaskTracker,
    reason: &str,
    background_runtime: &tokio::runtime::Handle,
) {
    info!(%reason, "shutting down...");
    eprintln!("shutting down. reason: {}", reason);
    cancel_token.cancel();
    tracker.close();
    background_runtime.spawn(async {
        warn!(
            timeout_secs = FORCE_ABORT_TIMEOUT_SECS,
            "attempting to shutdown. will forcefully abort after timeout"
        );
        eprintln!(
            "attempting to shutdown. will forcefully abort in {} seconds",
            FORCE_ABORT_TIMEOUT_SECS
        );
        tokio::time::sleep(Duration::from_secs(FORCE_ABORT_TIMEOUT_SECS)).await;
        std::process::abort();
    });
}

fn issue_cancel_and_close_tracker(
    cancel_token: &CancellationToken,
    tracker: &TaskTracker,
    message: &str,
) {
    info!(message);
    cancel_token.cancel();
    tracker.close();
}

// The start function starts various tasks, tracks them and handles shutdown signals.
async fn start(
    qq_config: config::QQConfig,
    _core_runtime: tokio::runtime::Handle,
    background_runtime: tokio::runtime::Handle,
) -> Result<()> {
    let start_span = tracing::Span::current();
    info!(%QQ_VERSION, "starting qq. use Ctrl+C (SIGINT) to shutdown");

    // WARN: Tasks spawned on the tracker may panic, but the panic won't be caught!
    let tracker = TaskTracker::new();
    let cancel_token = CancellationToken::new();
    let fatal_errors_encountered = Arc::new(AtomicBool::new(false));

    {
        let cancel_token = cancel_token.clone();
        let tracker = tracker.clone();
        let background_runtime_clone = background_runtime.clone();
        background_runtime.spawn(async move {
            let mut times_received = 0;
            loop {
                match tokio::signal::ctrl_c().await {
                    Ok(()) => {
                        if times_received == 0 {
                            issue_shutdown(
                                &cancel_token,
                                &tracker,
                                "received SIGINT (Ctrl+C)",
                                &background_runtime_clone,
                            );
                            warn!("use Ctrl+C (SIGINT) again to forcefully abort");
                            times_received += 1;
                        } else {
                            error!(reason = "received SIGINT (Ctrl+C) again", "aborting...");
                            std::process::abort();
                        }
                    }
                    Err(e) => {
                        panic!(
                            "unable to listen for shutdown signal (SIGINT) (Ctrl+C): {}",
                            e
                        );
                    }
                }
            }
        });
    }

    // if there are any fatal errors (panics), we should shut down by cancelling
    // all tasks that are willing to listen to the cancellation signal
    // for graceful shutdown (cancel)
    {
        let _default_panic = std::panic::take_hook();
        let cancel_token = cancel_token.clone();
        let tracker = tracker.clone();
        let background_runtime_clone = background_runtime.clone();
        let fatal_errors_encountered = fatal_errors_encountered.clone();
        std::panic::set_hook(Box::new(move |panic_info| {
            // let cancel_token = cancel_token.clone();
            // let tracker = tracker.clone();
            // let fatal_errors_encountered = fatal_errors_encountered.clone();
            let mut info = String::from(panic_info.to_string());
            if let Some(s) = panic_info.payload().downcast_ref::<&str>() {
                info.push_str(*s);
            };

            error!(%info, "qq panicked");
            log_error!("qq panicked: {}", info);
            fatal_errors_encountered.store(true, Ordering::Release);
            issue_shutdown(
                &cancel_token,
                &tracker,
                "fatal error occurred",
                &background_runtime_clone,
            );
            // NOTE: we should probably check if cancel has already been sent
            // and maybe we should arrange for aborting tasks? since receiving
            // panics during shutdown might not be great...
            // (we should probably abort on multiple panics)

            // default_panic(info);
        }));
    }

    let metrics_tracker = TaskTracker::new();
    let metrics_cancel_token = CancellationToken::new();
    // span instrumented within the function
    metrics_exporters::setup_metrics(
        &qq_config.metrics,
        &start_span,
        &metrics_tracker,
        &metrics_cancel_token,
    )
    .await;

    setup_process_metrics_collector(&qq_config.process_metrics, &start_span)
        .instrument(error_span!("process_metrics_collector"))
        .await;

    let (buffered_input_tx, buffered_input_rx) =
        mpsc::channel(qq_config.buffered_input_transformer_source_chan_size);
    let (matcher_tx, matcher_rx) = mpsc::channel(qq_config.matcher_source_chan_size);

    let mut buffered_input = BufferedInputInputTransformer::new(buffered_input_rx, matcher_tx);
    {
        let start_span = start_span.clone();
        tracker.spawn(
            async move {
                buffered_input.run_transformer().await;
            }
            .instrument(
                error_span!(parent: start_span, "input transformer", typ = "BufferedInput",),
            ),
        );
        info!("BufferedInput input transformer setup completed");
    }

    // transmitter gets dropped inside so that matcher doesn't wait for more messages
    // span instrumented within the function
    setup::setup_inputs_with_transformers(
        &qq_config.inputs_with_transformers,
        buffered_input_tx,
        &tracker,
        &cancel_token,
        &start_span,
    )
    .await;

    let mut matcher = HyperscanPCREMatcher::new(qq_config.matcher.max_concurrent_match_tasks as u8);
    setup_hyperscan_pcre_matcher(
        &mut matcher,
        &qq_config.matcher.hyperscan_database_dir,
        config::read_patterns_from_patterns_files(&qq_config.matcher.pattern_sets).await,
        qq_config.max_concurrent_pattern_compilation_tasks,
    )
    .instrument(error_span!("matcher_setup"))
    .await;

    // pattern set name -> [writer sender, writer sender, ...]
    //
    // this is used to send captured data from the matcher to all the writers
    // that are interested in the data. The writers interested in the data
    // will be determined by the pattern set names specified in the output config
    // and they will insert the sender part of the MPSC channel into the vec.
    //
    // NOTE: this will always contain all the pattern sets as keys
    let mut patterns_set_writers_vecs: HashMap<String, Vec<mpsc::Sender<GenericWriterMessage>>> =
        HashMap::new();
    matcher.patterns().iter().for_each(|pattern| {
        patterns_set_writers_vecs.insert(pattern.key().clone(), vec![]);
    });

    // span instrumented within the function
    setup::setup_outputs(
        &qq_config.outputs,
        &mut patterns_set_writers_vecs,
        &tracker,
        &start_span,
    )
    .await;

    // we can close the tracker since the matcher (and consequently writers) will be alive
    // for as long as the feeders hold onto the transmitters (tx),
    // so we can stop when feeder stops
    tracker.close();
    metrics_tracker.close();

    tracker.spawn(
        async move {
            matcher
                .match_and_write(matcher_rx, &patterns_set_writers_vecs)
                .await;
            warn!("matcher has stopped");
        }
        .instrument(error_span!("matcher", typ = "HyperscanPCRE")),
    );

    tracker.wait().await;
    info!("all matcher, feeders and writers have shutdown. shutting down qq");

    issue_cancel_and_close_tracker(
        &metrics_cancel_token,
        &metrics_tracker,
        "shutting down metrics exporters...",
    );
    metrics_tracker.wait().await;

    // we currently only track fatal errors (to return non-zero exit code)
    if fatal_errors_encountered.load(Ordering::Acquire) {
        return Err(anyhow!("error encountered during execution"));
    }
    Ok(())
}

// The main function parses CLI args, sets up logging, and starts the tokio runtime,
// then blocks on the `start` function, which is the core logic entry point
fn main() -> Result<()> {
    // TODO: configure this
    env_logger::init(); // we use this for barebones logging to stderr

    let args = config::Args::parse();
    log_info!("Starting QQ: v{QQ_VERSION}. Use Ctrl+C (SIGINT) to shutdown");

    // TODO: better error/HELP messages for parsing config can be helpful
    let config_file_name = &args.config;
    let config_file_content = std::fs::read_to_string(config_file_name)
        .context("error reading file. skipping patterns in file")?;
    let qq_config = if config_file_name.ends_with(".ron") {
        ron::de::from_str::<config::QQConfig>(&config_file_content)?
    } else if config_file_name.ends_with(".json") {
        serde_json::from_str::<config::QQConfig>(&config_file_content)?
    } else {
        bail!("unsupported file format (only JSON/RON are supported). skipping patterns in file");
    };

    config::validate_qq_config(&qq_config).context("error validating QQ configuration")?;

    info!(
        num_threads = BACKGROUND_RUNTIME_WORKER_THREADS,
        "setting up background runtime"
    );
    // We'll use this tokio runtime for certain type of tasks, like logging, panic handling, etc.
    let background_runtime = runtime::Builder::new_multi_thread()
        .worker_threads(BACKGROUND_RUNTIME_WORKER_THREADS)
        .enable_io()
        .enable_time()
        .build()
        .context("error setting up background runtime")?;

    let background_runtime = scopeguard::guard(background_runtime, |background_runtime| {
        log_info!("waiting for background tasks to complete");
        background_runtime.block_on(async {
            if let Some(tracer_provider) = GLOBAL_OTEL_SDK_TRACER_PROVIDER.get() {
                log_info!("shutting down tracer provider");
                tracer_provider.force_flush(); // TODO: handle error
                match tracer_provider.shutdown() {
                    Ok(_) => log_info!("tracing provider shutdown successful"),
                    Err(e) => log_error!("tracing provider shutdown failed: {}", e),
                }
            }
            if let Some(logger_provider) = GLOBAL_OTEL_SDK_LOGGER_PROVIDER.get() {
                log_info!(
                    "shutting down logger provider. ignore errors regarding \
                    \"cannot send message to batch processor as the channel is closed\""
                );
                logger_provider.force_flush(); // TODO: handle error
                match logger_provider.shutdown() {
                    Ok(_) => log_info!("logger provider shutdown successful"),
                    Err(e) => log_error!("logger provider shutdown failed: {}", e),
                }
            }
        });
        log_info!("background tasks completed");
    });

    // setup logging/tracing/metrics

    let run_id = Uuid::new_v4().to_string();

    match logging::setup_logging(
        &qq_config,
        run_id.clone(),
        background_runtime.handle().clone(),
    ) {
        Ok(Some(logger)) => log_info!("logger setup successful ({})", logger),
        Err(e) => {
            log_error!(
                "error setting up default global logger ({}): {}",
                qq_config.logging,
                e
            );
            if matches!(qq_config.metrics, MetricsType::SigNoz { .. }) {
                log_warn!("signoz metrics might not work as expected due to an interlink with the logging layer");
            }
        }
        _ => {}
    }

    // We set the instance information and enable it only for SigNoz metrics
    match qq_config.metrics {
        // Use the following config when you wanna test stuff
        // MetricsType::SigNoz { .. } | MetricsType::Stdout { .. } => {
        MetricsType::SigNoz { .. } => {
            if let Err(e) = RUN_ID.set(run_id.clone()) {
                panic!("error setting instance id: {}", e);
            }
            if let Err(e) = INSTANCE_NAME.set(qq_config.instance_name.clone()) {
                panic!("error setting instance name: {}", e);
            }
            info!(run_id = %run_id, instance_name = %qq_config.instance_name, "QQ instance information set");
            eprintln!(
                "run_id: {}, instance_name: {}",
                run_id, qq_config.instance_name
            );
        }
        _ => {}
    }
    // TODO: temporarily replace `metrics` create with `tracing_opentelemetry`
    // (https://docs.rs/tracing-opentelemetry/latest/tracing_opentelemetry/struct.MetricsLayer.html)
    // OR create the `metrics` to `otel` exporter thing

    info!(
        num_threads = qq_config.core_runtime_worker_threads,
        "setting up core worker runtime"
    );
    // Create a multi-threaded runtime with worker threads
    let core_runtime = runtime::Builder::new_multi_thread()
        .worker_threads(qq_config.core_runtime_worker_threads)
        .enable_io()
        .enable_time()
        .build()
        .context("error setting up core runtime")?;

    let core_runtime_handle = core_runtime.handle().clone();
    let background_runtime_handle = background_runtime.handle().clone();
    // Use the runtime to spawn tasks.
    // returned errors are propagated, and become the return code of the program
    let result = core_runtime.block_on(async move {
        start(qq_config, core_runtime_handle, background_runtime_handle)
            .instrument(add_instance_info!(error_span!(
                "QQ",
                run_id = field::Empty,
                instance_name = field::Empty,
                version = field::Empty,
            )))
            .await
    });
    log_info!("core tasks completed");

    return result.context("fatal errors encountered while running tasks");
}
