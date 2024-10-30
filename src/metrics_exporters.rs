// Copyright 2026 Everpure
// SPDX-License-Identifier: Apache-2.0

//! This module contains the code for setting up metrics exporters.

use super::config::MetricsType;
// Metrics ecosystem is not yet 1.0, so it may not be fully stable.
// it could be replaced with OTEL if needed (but OTEL is alpha)
use metrics_tracing_context::TracingContextLayer;
use metrics_util::{layers::Layer, RecoverableRecorder};
use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr},
    time::Duration,
};
use tokio_util::{sync::CancellationToken, task::TaskTracker};
use tracing::*;

pub async fn setup_metrics(
    qq_config_metrics: &MetricsType,
    start_span: &Span,
    metrics_tracker: &TaskTracker,
    metrics_cancel_token: &CancellationToken,
) {
    info!("setting up metrics recorder");
    match qq_config_metrics {
        MetricsType::MetricsObserver { port } => async {
                    let port = *port;
            // TODO: proper cancellation needs to be implemented here
            let metrics_exporter_tcp_builder = metrics_exporter_tcp::TcpBuilder::new();
            if let Err(_) = match metrics_exporter_tcp_builder
                .listen_address(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port))
                .build()
            {
                Ok(tcp_recorder) => {
                    let layered_recorder = TracingContextLayer::all().layer(tcp_recorder);
                    match RecoverableRecorder::new(layered_recorder).install() {
                        Ok(handle) => {
                            let metrics_cancel_token = metrics_cancel_token.clone();
                            metrics_tracker.spawn(async move {
                                info!(
                                    endpoint = %format!("{}:{}", IpAddr::V4(Ipv4Addr::LOCALHOST), port),
                                    state = "started",
                                );
                                metrics_cancel_token.cancelled().await;
                                handle.into_inner();
                                warn!(
                                    "TCP (metrics-observer) metrics recorder is not cancellable \
                                    possibly leading to metrics data loss"
                                );
                            }
                            .instrument(error_span!(parent: start_span, "metrics_recorder",
                                exporter = "TCP (metrics-observer)"
                            )));
                            Ok(())
                        }
                        Err(error) => {
                            error!(%error, exporter = "TCP (metrics-observer)", stage="install");
                            Err(())
                        }
                    }
                }
                Err(error) => {
                    error!(%error, exporter = "TCP (metrics-observer)", stage="build");
                    Err(())
                }
            } {
                warn!(
                    exporter = "TCP (metrics-observer)",
                    "metrics will not be exported"
                );
            }
        }
        .instrument(error_span!("metrics_recorder_setup", typ = %qq_config_metrics, %port)).await,
        MetricsType::Stdout { interval_secs } => async {
            let interval_secs = *interval_secs;
            if let Err(_) = match metrics_exporter_influx::InfluxBuilder::new()
                .with_writer(std::io::stdout())
                .with_duration(Duration::from_secs(interval_secs))
                .build()
            {
                Ok((influx_recorder, exporter)) => {
                    tokio::spawn(exporter);
                    let layered_recorder = TracingContextLayer::all().layer(influx_recorder);
                    match RecoverableRecorder::new(layered_recorder).install() {
                        Ok(handle) => {
                            let metrics_cancel_token = metrics_cancel_token.clone();
                            metrics_tracker.spawn(
                                async move {
                                    info!(%interval_secs, state = "started");
                                    metrics_cancel_token.cancelled().await;
                                    info!("cancellation requested. stopping metrics recorder");
                                    handle.into_inner();
                                }
                                .instrument(error_span!(parent: start_span, "metrics_recorder",
                                    exporter = "stdout")),
                            );
                            Ok(())
                        }
                        Err(error) => {
                            error!(%error, exporter = "stdout", stage="install");
                            Err(())
                        }
                    }
                }
                Err(error) => {
                    error!(%error, exporter = "stdout", stage="build");
                    Err(())
                }
            } {
                warn!(exporter = "stdout", "metrics will not be exported");
            }
        }
        .instrument(error_span!("metrics_recorder_setup",
            typ = %qq_config_metrics, %interval_secs
        ))
        .await,
        MetricsType::File {
            filepath,
            interval_secs,
        } => async {
            let filepath = filepath.clone();
            let interval_secs = *interval_secs;
            if let Err(_) =
                match std::fs::File::create(&filepath) {
                    Ok(file) => {
                        match metrics_exporter_influx::InfluxBuilder::new()
                            .with_writer(file)
                            .with_duration(Duration::from_secs(interval_secs))
                            .build()
                        {
                            Ok((influx_recorder, exporter)) => {
                                tokio::spawn(exporter);
                                let layered_recorder =
                                    TracingContextLayer::all().layer(influx_recorder);
                                match RecoverableRecorder::new(layered_recorder).install() {
                                    Ok(handle) => {
                                        let metrics_cancel_token = metrics_cancel_token.clone();
                                        metrics_tracker.spawn(
                                            async move {
                                                info!(%interval_secs, state = "started");
                                                metrics_cancel_token.cancelled().await;
                                                info!(
                                                "cancellation requested. stopping metrics recorder"
                                            );
                                                handle.into_inner();
                                            }
                                            .instrument(error_span!(
                                                parent: start_span, "metrics_recorder",
                                                exporter = "file", %filepath,
                                            )),
                                        );
                                        Ok(())
                                    }
                                    Err(error) => {
                                        error!(%error, exporter = "file", stage="install");
                                        Err(())
                                    }
                                }
                            }
                            Err(error) => {
                                error!(%error, exporter = "file", stage="build");
                                Err(())
                            }
                        }
                    }
                    Err(error) => {
                        error!(%error, exporter = "file", stage="build");
                        Err(())
                    }
                }
            {
                warn!(exporter = "file", "metrics will not be exported");
            }
        }
        .instrument(error_span!("metrics_recorder_setup",
            typ = %qq_config_metrics, %filepath, %interval_secs
        ))
        .await,
        MetricsType::SigNoz {
            endpoint_host,
            endpoint_port,
            interval_secs,
        } => {let endpoint = format!("http://{}:{}/api/v2/write", endpoint_host, endpoint_port);async {
            let interval_secs = *interval_secs;
            if let Err(_) = match metrics_exporter_influx::InfluxBuilder::new().with_influx_api(
                endpoint.as_str(),
                "".to_string(),
                None,
                None,
                None,
                Some("µs".to_string()),
            ) {
                Ok(builder) => match builder
                    .with_duration(Duration::from_secs(interval_secs))
                    .build()
                {
                    Ok((influx_recorder, exporter)) => {
                        tokio::spawn(exporter);
                        let layered_recorder = TracingContextLayer::all().layer(influx_recorder);
                        match RecoverableRecorder::new(layered_recorder).install() {
                            Ok(handle) => {
                                let metrics_cancel_token = metrics_cancel_token.clone();
                                metrics_tracker.spawn(
                                    async move {
                                        info!(%interval_secs, state = "started");
                                        metrics_cancel_token.cancelled().await;
                                        info!("cancellation requested. stopping metrics recorder");
                                        handle.into_inner();
                                    }
                                    .instrument(
                                        error_span!(parent: start_span, "metrics_recorder",
                                            exporter = "SigNoz", %endpoint),
                                    ),
                                );
                                Ok(())
                            }
                            Err(error) => {
                                error!(%error, exporter = "SigNoz", stage="install");
                                Err(())
                            }
                        }
                    }
                    Err(error) => {
                        error!(%error, exporter = "SigNoz", stage="build");
                        Err(())
                    }
                },
                Err(error) => {
                    error!(%error, exporter = "SigNoz", stage="build");
                    Err(())
                }
            } {
                warn!(exporter = "SigNoz", "metrics will not be exported");
            }
        }
        .instrument(error_span!("metrics_recorder_setup",
            typ = %qq_config_metrics, %endpoint, %interval_secs
        ))
        .await}
        MetricsType::None => {
            warn!("metrics will not be exported");
        }
    }
}
