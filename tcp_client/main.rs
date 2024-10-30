// Copyright 2026 Everpure
// SPDX-License-Identifier: Apache-2.0

use std::io::IsTerminal;
use std::time::Duration;

use anyhow::{Context, Result};
use clap::command;
use clap::Parser as ClapParser;
use tokio::io::AsyncSeekExt;
use tokio::task::JoinSet;
use tokio::{
    fs::File,
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};
use tracing::*;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::EnvFilter;
use tracing_subscriber::Layer;
use tracing_subscriber::Registry;

const MAX_FEEDER_SLICE_SIZE: usize = 128 * 1024; // 128KB
const BLOCK_TRANSMIT_INTERVAL: Duration = Duration::from_millis(0);
const DEFAULT_TIMES_TO_TRANSMIT: u32 = 1;

/// TCP client to transmit file content
#[derive(ClapParser, Debug)]
#[command(version, about)]
struct Args {
    /// Port to connect to
    /// Default: 8080
    #[clap(short, long, default_value = "8080")]
    port: u16,
    /// Files to send
    #[clap(required = true)]
    files: Vec<String>,
}

#[instrument(skip_all, fields(%file, addr = %stream.local_addr().unwrap()))]
async fn send_file(mut stream: TcpStream, file: String, times: u32) -> Result<(), ()> {
    let mut buffer = [0u8; MAX_FEEDER_SLICE_SIZE * 2];

    let mut file = match File::open(file).await {
        Ok(file) => file,
        Err(e) => {
            error!("Error: failed to open file: {}", e);
            return Err(());
        }
    };
    info!("opened file. transmitting...");
    for time in 1..=times {
        if let Err(e) = file.seek(std::io::SeekFrom::Start(0)).await {
            error!("Error: failed to seek to start of file: {}", e);
            return Err(());
        }
        info!("transmission {}/{} started", time, times);
        loop {
            match file.read(&mut buffer).await {
                Ok(len) => {
                    if len == 0 {
                        // since buffer is not zero size, this means EOF
                        break;
                    }
                    if let Err(e) = stream.write_all(&buffer[..len]).await {
                        error!("Error: failed to write to stream: {}", e);
                        return Err(());
                    }
                }
                Err(e) => {
                    error!("Error: failed to read from file: {}", e);
                    return Err(());
                }
            }
            tokio::time::sleep(BLOCK_TRANSMIT_INTERVAL).await;
        }
        info!("transmission {} complete", time);
    }
    info!("transmission complete");
    Ok(())
}

async fn connect_and_send_files(port: u16, files: &Vec<String>) -> Result<(), ()> {
    let mut set = JoinSet::new();
    let times_to_transmit = std::env::var("TIMES_TO_TRANSMIT")
        .unwrap_or_else(|_| DEFAULT_TIMES_TO_TRANSMIT.to_string())
        .parse::<u32>()
        .unwrap_or(DEFAULT_TIMES_TO_TRANSMIT);
    let mut error_encountered = false;
    'files_loop: for file in files {
        let mut tries_left = 5;
        loop {
            match TcpStream::connect(format!("localhost:{}", port)).await {
                Ok(stream) => {
                    info!(address = %stream.local_addr().unwrap(), "connected to server");
                    let file = file.clone();
                    set.spawn(send_file(stream, file, times_to_transmit));
                    break;
                }
                Err(e) => {
                    if tries_left == 0 {
                        error!("Error: failed to connect to server: {}", e);
                        error_encountered = true;
                        break 'files_loop;
                    } else {
                        error!("Retrying... failed to connect to server: {}", e);
                        tries_left -= 1;
                        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                    }
                }
            }
        }
    }
    while let Some(res) = set.join_next().await {
        if let Err(_) = res {
            error_encountered = true;
        }
    }
    if error_encountered {
        return Err(());
    }
    Ok(())
}

fn init_logger() -> Result<()> {
    let rust_log_env_filter = if let Ok(_) = std::env::var("RUST_LOG") {
        // Parse an `EnvFilter` configuration from the `RUST_LOG` environment variable.
        EnvFilter::try_from_default_env().context("error parsing RUST_LOG environment variable")?
    } else {
        // TODO: get from args
        EnvFilter::try_new("info").unwrap()
    };

    // Check if stdout is a terminal
    let use_ansi = std::io::stdout().is_terminal();

    let event_format = tracing_subscriber::fmt::format()
        // set time format to 2024-03-13 09:30:09.776155
        .with_timer(tracing_subscriber::fmt::time::ChronoLocal::new(
            "%Y-%m-%d %H:%M:%S%.6f".to_string(),
        ))
        .with_level(true)
        .with_target(true)
        .with_ansi(use_ansi)
        // TODO: Following can be enabled for detailed diags (from config)
        // .with_file(true)
        // .with_line_number(true)
        // .with_thread_ids(true)
        // .with_thread_names(true)
        ;

    let fmt_layer = tracing_subscriber::fmt::layer()
        .event_format(event_format)
        // TODO: Following can be enabled for detailed diags (from config)
        // .with_span_events(fmt::format::FmtSpan::FULL)
        // Apply the filter to this layer *only*.
        .with_filter(rust_log_env_filter);

    let subscriber = Registry::default();
    let subscriber = subscriber.with(fmt_layer);

    if let Err(e) = tracing::subscriber::set_global_default(subscriber) {
        eprintln!(
            "Error setting up default global logger \
            (tracing subscriber: FmtSubscriber (stdout)): {}",
            e
        );

        // TODO: setup a default logger to stderr (fern, or regular)
    };

    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();
    init_logger()?;
    if let Err(_) = connect_and_send_files(args.port, &args.files).await {
        error!("Error: failed to send files");
        return Err(anyhow::Error::msg("failed to send files"));
    }
    info!("Files sent successfully");
    Ok(())
}
