// Copyright 2026 Everpure
// SPDX-License-Identifier: Apache-2.0

//! Logging related stuff

use std::{fs::File, io::IsTerminal as _, time::Duration};

use ::log::{error as log_error, info as log_info, warn as log_warn};
use anyhow::{bail, Context, Result};
use config::LoggingType;
use metrics_tracing_context::MetricsLayer;
use opentelemetry::{trace::TracerProvider as _, KeyValue};
use opentelemetry_appender_tracing::layer::OpenTelemetryTracingBridge;
use opentelemetry_otlp::WithExportConfig as _;
use opentelemetry_sdk::{
    logs::BatchConfig as LogsBatchConfig, trace::BatchConfig as TraceBatchConfig, Resource,
};
use opentelemetry_semantic_conventions as otel_semcon;

use tracing_opentelemetry::OpenTelemetryLayer;
use tracing_subscriber::prelude::*;
use tracing_subscriber::{layer::SubscriberExt, EnvFilter, Registry};

use crate::config;

fn set_opentelemetry_global_handler() {
    if let Err(error) = opentelemetry::global::set_error_handler(|error| {
        use opentelemetry::global::Error;
        match error {
            Error::Metric(err) => {
                log_error!("OpenTelemetry metrics error occurred: {}", err)
            }
            Error::Trace(err) => log_error!("OpenTelemetry trace error occurred: {}", err),
            Error::Log(err) => log_error!("OpenTelemetry log error occurred: {}", err),
            Error::Propagation(err) => {
                log_error!("OpenTelemetry propagation error occurred: {}", err)
            }
            Error::Other(err_msg) => {
                log_error!("OpenTelemetry error occurred: {}", err_msg)
            }
            _ => log_error!("OpenTelemetry (Unclassified) error occurred: {:?}", error),
        }
    }) {
        log_error!("error setting error handler for OpenTelemetry: {}", error);
    }
}

/// Create a Resource that captures information about the entity for which telemetry is recorded.
fn create_otel_resource(
    service_name: String,
    service_version: String,
    instance_name: String,
    instance_id: String,
) -> Resource {
    Resource::from_schema_url(
        [
            KeyValue::new(otel_semcon::attribute::SERVICE_NAME, service_name),
            KeyValue::new(otel_semcon::attribute::SERVICE_VERSION, service_version),
            KeyValue::new(otel_semcon::attribute::SERVICE_NAMESPACE, instance_name),
            KeyValue::new(otel_semcon::attribute::SERVICE_INSTANCE_ID, instance_id),
        ],
        otel_semcon::SCHEMA_URL,
    )
}

pub fn setup_logging(
    qq_config: &config::QQConfig,
    instance_id: String,
    background_runtime: tokio::runtime::Handle,
) -> Result<Option<String>> {
    match &qq_config.logging {
        LoggingType::Stdout => {
            // Check if stdout is a terminal
            let use_ansi = std::io::stdout().is_terminal();

            let rust_log_env_filter = if let Ok(_) = std::env::var("RUST_LOG") {
                // Parse an `EnvFilter` configuration from the `RUST_LOG` environment variable.
                EnvFilter::try_from_default_env()
                    .context("error parsing RUST_LOG environment variable")?
            } else {
                // TODO: get from args
                EnvFilter::try_new("info").unwrap()
            };

            let event_format = tracing_subscriber::fmt::format()
                // set time format to 2024-03-13 09:30:09.776155
                .with_timer(tracing_subscriber::fmt::time::ChronoLocal::new(
                    "%Y-%m-%d %H:%M:%S%.6f".to_string(),
                ))
                .with_level(true)
                .with_target(false)
                // TODO: Following can be enabled for detailed diags (from config)
                // .with_target(true)
                // .with_file(true)
                // .with_line_number(true)
                // .with_thread_ids(true)
                // .with_thread_names(true)
                ;

            let fmt_layer = tracing_subscriber::fmt::layer()
                .event_format(event_format)
                .with_ansi(use_ansi)
                // TODO: Following can be enabled for detailed diags (from config)
                // .with_span_events(fmt::format::FmtSpan::FULL)
                // Apply the filter to this layer *only*.
                .with_filter(rust_log_env_filter);

            let subscriber = Registry::default();
            let subscriber = subscriber.with(MetricsLayer::new());
            let subscriber = subscriber.with(fmt_layer);

            if let Err(e) = tracing::subscriber::set_global_default(subscriber) {
                bail!(e);
            } else {
                return Ok(Some(qq_config.logging.to_string()));
            }
        }
        LoggingType::File { filepath } => {
            let rust_log_env_filter = if let Ok(_) = std::env::var("RUST_LOG") {
                // Parse an `EnvFilter` configuration from the `RUST_LOG` environment variable.
                EnvFilter::try_from_default_env()
                    .context("error parsing RUST_LOG environment variable")?
            } else {
                // TODO: get from args
                EnvFilter::try_new("info").unwrap()
            };

            let event_format = tracing_subscriber::fmt::format()
                // set time format to 2024-03-13 09:30:09.776155
                .with_timer(tracing_subscriber::fmt::time::ChronoLocal::new(
                    "%Y-%m-%d %H:%M:%S%.6f".to_string(),
                ))
                .with_level(true)
                .with_target(false)
                // TODO: Following can be enabled for detailed diags (from config)
                // .with_target(true)
                // .with_file(true)
                // .with_line_number(true)
                // .with_thread_ids(true)
                // .with_thread_names(true)
                ;

            let fmt_layer = tracing_subscriber::fmt::layer()
                .event_format(event_format)
                .with_writer(File::create(filepath)?)
                .with_ansi(false)
                // TODO: Following can be enabled for detailed diags (from config)
                // .with_span_events(fmt::format::FmtSpan::FULL)
                // Apply the filter to this layer *only*.
                .with_filter(rust_log_env_filter);

            let subscriber = Registry::default();
            let subscriber = subscriber.with(MetricsLayer::new());
            let subscriber = subscriber.with(fmt_layer);

            if let Err(e) = tracing::subscriber::set_global_default(subscriber) {
                bail!(e);
            } else {
                return Ok(Some(qq_config.logging.to_string()));
            }
        }
        LoggingType::OtelTracesWithStdout {
            endpoint,
            batch_export_timeout_secs,
        } => {
            // refer https://github.com/tokio-rs/tracing-opentelemetry/blob/v0.1.x/examples/opentelemetry-otlp.rs

            set_opentelemetry_global_handler();

            let use_ansi = std::io::stdout().is_terminal();

            let rust_log_env_filter = if let Ok(_) = std::env::var("RUST_LOG") {
                // Parse an `EnvFilter` configuration from the `RUST_LOG` environment variable.
                EnvFilter::try_from_default_env()
                    .context("error parsing RUST_LOG environment variable")?
            } else {
                // TODO: get from args
                EnvFilter::try_new("info").unwrap()
            };

            let event_format = tracing_subscriber::fmt::format()
                // set time format to 2024-03-13 09:30:09.776155
                .with_timer(tracing_subscriber::fmt::time::ChronoLocal::new(
                    "%Y-%m-%d %H:%M:%S%.6f".to_string(),
                ))
                .with_level(true)
                .with_target(false)
                // TODO: Following can be enabled for detailed diags (from config)
                // .with_target(true)
                // .with_file(true)
                // .with_line_number(true)
                // .with_thread_ids(true)
                // .with_thread_names(true)
                ;

            let fmt_layer = tracing_subscriber::fmt::layer()
                .event_format(event_format)
                .with_ansi(use_ansi)
                // TODO: Following can be enabled for detailed diags (from config)
                // .with_span_events(fmt::format::FmtSpan::FULL)
                // Apply the filter to this layer *only*.
                .with_filter(rust_log_env_filter);

            let resource = {
                let service_instance_id = instance_id.clone();
                let service_name = env!("CARGO_PKG_NAME").to_string();
                let service_version = env!("CARGO_PKG_VERSION").to_string();
                let service_namespace = qq_config.instance_name.clone();
                log_info!(
                    service_instance_id = service_instance_id.as_str(),
                    service_name = service_name.as_str(),
                    service_version = service_version.as_str(),
                    service_namespace = service_namespace.as_str();
                    "initializing OTEL tracer with resource info"
                );

                create_otel_resource(
                    service_name,
                    service_version,
                    service_namespace,
                    service_instance_id,
                )
            };

            let subscriber = background_runtime.block_on(async move {
                let trace_exporter = opentelemetry_otlp::new_exporter()
                    .tonic()
                    .with_endpoint(endpoint)
                    .with_timeout(Duration::from_secs(*batch_export_timeout_secs));

                let otel_tracer_provider = opentelemetry_otlp::new_pipeline()
                    .tracing()
                    .with_trace_config(
                        opentelemetry_sdk::trace::Config::default().with_resource(resource.clone()),
                    )
                    .with_batch_config(TraceBatchConfig::default()) //TODO: configure this
                    .with_exporter(trace_exporter)
                    .install_batch(opentelemetry_sdk::runtime::Tokio)
                    .unwrap();
                crate::GLOBAL_OTEL_SDK_TRACER_PROVIDER
                    .set(otel_tracer_provider.clone())
                    .unwrap();
                let otel_tracer = otel_tracer_provider.tracer("tracing-otel-subscriber");

                let subscriber = Registry::default();
                let subscriber = subscriber.with(MetricsLayer::new());
                let subscriber = subscriber.with(fmt_layer);
                let subscriber = subscriber.with(OpenTelemetryLayer::new(otel_tracer));

                subscriber
            });

            if let Err(e) = tracing::subscriber::set_global_default(subscriber) {
                bail!(e);
            } else {
                return Ok(Some(qq_config.logging.to_string()));
            }
        }
        LoggingType::OtelLogsWithStdout {
            endpoint,
            batch_export_timeout_secs,
        } => {
            // refer: https://github.dev/andeya/myotel

            set_opentelemetry_global_handler();

            let use_ansi = std::io::stdout().is_terminal();

            let rust_log_env_filter = if let Ok(_) = std::env::var("RUST_LOG") {
                // Parse an `EnvFilter` configuration from the `RUST_LOG` environment variable.
                EnvFilter::try_from_default_env()
                    .context("error parsing RUST_LOG environment variable")?
            } else {
                // TODO: get from args
                EnvFilter::try_new("info").unwrap()
            };

            let event_format = tracing_subscriber::fmt::format()
                // set time format to 2024-03-13 09:30:09.776155
                .with_timer(tracing_subscriber::fmt::time::ChronoLocal::new(
                    "%Y-%m-%d %H:%M:%S%.6f".to_string(),
                ))
                .with_level(true)
                .with_target(false)
                // TODO: Following can be enabled for detailed diags (from config)
                // .with_target(true)
                // .with_file(true)
                // .with_line_number(true)
                // .with_thread_ids(true)
                // .with_thread_names(true)
                ;

            let fmt_layer = tracing_subscriber::fmt::layer()
                .event_format(event_format)
                .with_ansi(use_ansi)
                // TODO: Following can be enabled for detailed diags (from config)
                // .with_span_events(fmt::format::FmtSpan::FULL)
                // Apply the filter to this layer *only*.
                .with_filter(rust_log_env_filter);

            let resource = {
                let service_instance_id = instance_id.clone();
                let service_name = env!("CARGO_PKG_NAME").to_string();
                let service_version = env!("CARGO_PKG_VERSION").to_string();
                let service_namespace = qq_config.instance_name.clone();
                log_info!(
                    service_instance_id = service_instance_id.as_str(),
                    service_name = service_name.as_str(),
                    service_version = service_version.as_str(),
                    service_namespace = service_namespace.as_str();
                    "initializing OTEL logger with resource info"
                );

                create_otel_resource(
                    service_name,
                    service_version,
                    service_namespace,
                    service_instance_id,
                )
            };

            let subscriber = background_runtime.block_on(async move {
                let log_exporter = opentelemetry_otlp::new_exporter()
                    .tonic()
                    .with_endpoint(endpoint)
                    .with_timeout(Duration::from_secs(*batch_export_timeout_secs));

                let logger_provider = opentelemetry_otlp::new_pipeline()
                    .logging()
                    .with_resource(resource)
                    .with_batch_config(LogsBatchConfig::default()) //TODO: configure this
                    .with_exporter(log_exporter)
                    .install_batch(opentelemetry_sdk::runtime::Tokio)
                    .unwrap();
                crate::GLOBAL_OTEL_SDK_LOGGER_PROVIDER
                    .set(logger_provider.clone())
                    .unwrap();

                let subscriber = Registry::default();
                let subscriber = subscriber.with(MetricsLayer::new());
                let subscriber = subscriber.with(fmt_layer);
                let subscriber = subscriber.with(OpenTelemetryTracingBridge::new(&logger_provider));

                subscriber
            });

            if let Err(e) = tracing::subscriber::set_global_default(subscriber) {
                bail!(e);
            } else {
                return Ok(Some(qq_config.logging.to_string()));
            }
        }
        LoggingType::None => {
            let subscriber = Registry::default();
            if let Err(e) = tracing::subscriber::set_global_default(subscriber) {
                bail!(e);
            } else {
                log_warn!("logging is disabled");
                return Ok(None);
            }
        }
    }
}
