pub mod cli;
pub mod config;
pub mod discord;
pub mod models;
pub mod monitor;

use anyhow::Result;
use clap::Parser;
use std::sync::Arc;
use tokio::sync::RwLock;
use tracing::{error, info};

use crate::cli::{Cli, Commands};
use crate::config::{ensure_data_files, ConfigManager};
use crate::monitor::MonitorDaemon;

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_env("LOG_LEVEL")
                .unwrap_or_else(|_| "uptime_monitor=info,error".into()),
        )
        .init();

    let cli = Cli::parse();
    let config_path = "/data/config.json";
    let downtime_path = "/data/downtime.json";

    match cli.command {
        Commands::Help { command } => {
            if let Some(cmd) = command {
                let args: Vec<String> = std::env::args().collect();
                let help_args = vec![args[0].clone(), cmd, "--help".to_string()];
                Cli::parse_from(&help_args);
            } else {
                Cli::parse_from(&["monitor", "--help"]);
            }
        }
        Commands::Add(args) => {
            cli::add_monitor(config_path, args).await?;
        }
        Commands::Remove { name } => {
            cli::remove_monitor(config_path, &name).await?;
        }
        Commands::List => {
            cli::list_monitors(config_path).await?;
        }
        Commands::Edit { name, args } => {
            cli::edit_monitor(config_path, &name, args).await?;
        }
        Commands::Stats => {
            cli::show_stats().await?;
        }
        Commands::Test { name, status } => {
            cli::test_notification(config_path, &name, &status).await?;
        }
        Commands::Daemon => {
            info!("Starting uptime monitor daemon...");

            // Ensure data directory and files exist
            if let Err(e) = ensure_data_files(config_path, downtime_path).await {
                error!("Failed to ensure data files exist: {}", e);
            }

            let config_manager = Arc::new(RwLock::new(
                ConfigManager::new(config_path, downtime_path).await?,
            ));
            let daemon = MonitorDaemon::new(config_manager);

            tokio::select! {
                result = daemon.run() => {
                    if let Err(e) = result {
                        error!("Daemon error: {}", e);
                        std::process::exit(1);
                    }
                }
                _ = tokio::signal::ctrl_c() => {
                    info!("Received shutdown signal, gracefully stopping...");
                }
            }
        }
    }

    Ok(())
}
