use crate::config::ConfigManager;
use crate::discord::DiscordNotifier;
use crate::models::{Monitor, StatusRange};
use anyhow::{bail, Result};
use reqwest::Client;
use clap::{Args, Parser, Subcommand};
use serde::{Deserialize, Serialize};
use sysinfo::{get_current_pid, System};
use tracing::info;

#[derive(Parser)]
#[command(name = "monitor")]
#[command(about = "A lightweight uptime monitoring tool with Discord notifications")]
#[command(version)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Commands,
}

#[derive(Subcommand)]
pub enum Commands {
    #[command(about = "Show this help message or help for a specific command")]
    Help {
        #[arg(help = "Command to show help for")]
        command: Option<String>,
    },

    #[command(about = "Add a new monitor target")]
    Add(MonitorArgs),

    #[command(about = "Remove a monitor target")]
    Remove {
        #[arg(help = "Name of the monitor to remove")]
        name: String,
    },

    #[command(about = "List all monitor targets")]
    List,

    #[command(about = "Edit an existing monitor")]
    Edit {
        #[arg(help = "Name of the monitor to edit")]
        name: String,

        #[command(flatten)]
        args: MonitorArgs,
    },

    #[command(about = "Show resource usage statistics")]
    Stats,

    #[command(about = "Send a test notification")]
    Test {
        #[arg(help = "Name of the monitor to test")]
        name: String,

        #[arg(help = "Status to simulate (up/down)", value_parser = ["up", "down"])]
        status: String,
    },

    #[command(about = "Run the monitoring daemon (runs automatically in container)")]
    Daemon,
}

#[derive(Args, Serialize, Deserialize, Debug, Clone)]
pub struct MonitorArgs {
    #[arg(
        long,
        short,
        help = "Monitor name (auto-converted to lowercase with dashes)"
    )]
    pub name: Option<String>,

    #[arg(
        long,
        short,
        help = "Display name for Discord (supports spaces and caps)"
    )]
    pub display_name: Option<String>,

    #[arg(long, short, help = "Endpoint URL to monitor")]
    pub endpoint: Option<String>,

    #[arg(long, help = "Bearer token for API authentication")]
    pub token: Option<String>,

    #[arg(long, help = "Accepted status code range (2xx, 3xx, 4xx)", value_parser = validate_status_range)]
    pub status_range: Option<String>,

    #[arg(long, help = "Check interval in seconds (1-360)", value_parser = validate_interval)]
    pub interval: Option<u64>,

    #[arg(long, help = "Number of retries before marking as down")]
    pub retries: Option<u32>,

    #[arg(long, help = "Check timeout in seconds")]
    pub timeout: Option<u64>,

    #[arg(long, help = "Discord webhook URL")]
    pub webhook: Option<String>,

    #[arg(long, help = "Discord role ID to ping")]
    pub role_id: Option<String>,

    #[arg(
        long,
        help = "Expected response body content (response must contain this to be healthy)"
    )]
    pub expected_response: Option<String>,
}

fn validate_status_range(s: &str) -> Result<String, String> {
    match s {
        "2xx" | "3xx" | "4xx" => Ok(s.to_string()),
        _ => Err("Status range must be 2xx, 3xx, or 4xx".to_string()),
    }
}

fn validate_interval(s: &str) -> Result<u64, String> {
    let interval: u64 = s
        .parse()
        .map_err(|_| "Interval must be a number".to_string())?;
    if interval < 1 || interval > 360 {
        Err("Interval must be between 1 and 360 seconds".to_string())
    } else {
        Ok(interval)
    }
}

pub fn normalize_monitor_name(name: &str) -> String {
    name.to_lowercase().replace(' ', "-")
}

pub async fn add_monitor(config_path: &str, args: MonitorArgs) -> Result<()> {
    let name = args
        .name
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("Name is required"))?;
    let normalized_name = normalize_monitor_name(name);

    let endpoint = args
        .endpoint
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("Endpoint is required"))?;
    let status_range = args
        .status_range
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("Status range is required"))?;
    let webhook = args
        .webhook
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("Webhook URL is required"))?;

    let monitor = Monitor {
        name: normalized_name.clone(),
        endpoint: endpoint.clone(),
        display_name: args.display_name,
        bearer_token: args.token,
        status_range: StatusRange::from_str(status_range)?,
        interval: args.interval.unwrap_or(60),
        retries: args.retries.unwrap_or(3),
        timeout: args.timeout.unwrap_or(30),
        webhook_url: webhook.clone(),
        role_id: args.role_id,
        expected_response: args.expected_response,
    };

    let mut config = ConfigManager::load_config(config_path).await?;

    if config.monitors.contains_key(&normalized_name) {
        bail!("Monitor '{}' already exists", normalized_name);
    }

    config.monitors.insert(normalized_name.clone(), monitor);
    ConfigManager::save_config(config_path, &config).await?;

    info!("Added monitor '{}'", normalized_name);
    Ok(())
}

pub async fn remove_monitor(config_path: &str, name: &str) -> Result<()> {
    let normalized_name = normalize_monitor_name(name);
    let mut config = ConfigManager::load_config(config_path).await?;

    if config.monitors.remove(&normalized_name).is_none() {
        bail!("Monitor '{}' not found", normalized_name);
    }

    ConfigManager::save_config(config_path, &config).await?;
    info!("Removed monitor '{}'", normalized_name);
    Ok(())
}

pub async fn list_monitors(config_path: &str) -> Result<()> {
    let config = ConfigManager::load_config(config_path).await?;

    if config.monitors.is_empty() {
        println!("No monitors configured");
        return Ok(());
    }

    println!("\nMonitors:");
    println!("{}", "=".repeat(80));

    for (name, monitor) in &config.monitors {
        let display = monitor.get_display_name();
        println!("\n {}", display);
        println!("   ID:          {}", name);
        println!("   Endpoint:    {}", monitor.endpoint);
        println!("   Interval:    {}s", monitor.interval);
        println!("   Status:      {}", monitor.status_range.to_str());
        if monitor.bearer_token.is_some() {
            println!("   Auth:        Bearer token set");
        }
        if monitor.role_id.is_some() {
            println!("   Discord:     Will ping role");
        }
    }
    println!();

    Ok(())
}

pub async fn edit_monitor(config_path: &str, name: &str, args: MonitorArgs) -> Result<()> {
    let normalized_name = normalize_monitor_name(name);
    let mut config = ConfigManager::load_config(config_path).await?;

    let monitor = config
        .monitors
        .get_mut(&normalized_name)
        .ok_or_else(|| anyhow::anyhow!("Monitor '{}' not found", normalized_name))?;

    if let Some(endpoint) = args.endpoint {
        monitor.endpoint = endpoint;
    }
    if let Some(display_name) = args.display_name {
        monitor.display_name = Some(display_name);
    }
    if let Some(token) = args.token {
        monitor.bearer_token = Some(token);
    }
    if let Some(status_range) = args.status_range {
        monitor.status_range = StatusRange::from_str(&status_range)?;
    }
    if let Some(interval) = args.interval {
        monitor.interval = interval;
    }
    if let Some(retries) = args.retries {
        monitor.retries = retries;
    }
    if let Some(timeout) = args.timeout {
        monitor.timeout = timeout;
    }
    if let Some(webhook) = args.webhook {
        monitor.webhook_url = webhook;
    }
    if let Some(role_id) = args.role_id {
        monitor.role_id = Some(role_id);
    }
    if let Some(expected_response) = args.expected_response {
        monitor.expected_response = Some(expected_response);
    }

    ConfigManager::save_config(config_path, &config).await?;
    info!("Updated monitor '{}'", normalized_name);
    Ok(())
}

pub async fn show_stats() -> Result<()> {
    let mut system = System::new_all();
    system.refresh_all();

    // Find the monitor daemon process (the long-running one, not this CLI)
    // The daemon has "daemon" in its cmdline args or is the parent process
    let daemon_process = system
        .processes()
        .values()
        .filter(|p| {
            let name = p.name().to_lowercase();
            name.contains("monitor") && p.run_time() > 5
        })
        .max_by_key(|p| p.run_time());

    // Use daemon process if found, otherwise use current process
    let (process, is_daemon) = match daemon_process {
        Some(p) => (p, true),
        None => {
            let pid = get_current_pid().map_err(|e| anyhow::anyhow!("Failed to get PID: {}", e))?;
            let p = system
                .process(pid)
                .ok_or_else(|| anyhow::anyhow!("Could not find current process"))?;
            (p, false)
        }
    };

    let pid = process.pid();

    println!("\n=== Application Resource Usage ===\n");

    if is_daemon {
        println!("[Daemon Process]");
    } else {
        println!("[CLI Process - Runtime may be inaccurate]");
    }
    println!();

    // Try to get detailed memory info from /proc/{pid}/status on Linux
    let detailed_mem = read_proc_status_for_pid(pid).await;

    if let Some(mem) = detailed_mem {
        println!("Memory (Detailed):");
        println!(
            "  Resident (RSS):     {:>8.2} MB",
            mem.vm_rss as f64 / 1024.0
        );
        println!(
            "  Peak Resident:      {:>8.2} MB",
            mem.vm_hwm as f64 / 1024.0
        );
        println!(
            "  Virtual (Total):    {:>8.2} MB",
            mem.vm_size as f64 / 1024.0
        );
        println!(
            "  Peak Virtual:       {:>8.2} MB",
            mem.vm_peak as f64 / 1024.0
        );
        println!();
        println!(
            "  Heap (Data):        {:>8.2} MB",
            mem.vm_data as f64 / 1024.0
        );
        println!(
            "  Stack:              {:>8.2} MB",
            mem.vm_stk as f64 / 1024.0
        );
        println!(
            "  Code (Text):        {:>8.2} MB",
            mem.vm_exe as f64 / 1024.0
        );
        println!(
            "  Shared Libraries:   {:>8.2} MB",
            mem.vm_lib as f64 / 1024.0
        );
        if mem.vm_swap > 0 {
            println!(
                "  Swap Used:          {:>8.2} MB",
                mem.vm_swap as f64 / 1024.0
            );
        }
    } else {
        // Fallback to sysinfo
        let mem_kb = process.memory();
        let mem_mb = mem_kb as f64 / 1024.0;
        println!("Memory:");
        println!("  Resident: {:.2} MB ({} KB)", mem_mb, mem_kb);

        let virt_mem_kb = process.virtual_memory();
        let virt_mem_mb = virt_mem_kb as f64 / 1024.0;
        println!("  Virtual:  {:.2} MB ({} KB)", virt_mem_mb, virt_mem_kb);
    }

    let cpu_usage = process.cpu_usage();
    println!("\nCPU Usage: {:.2}%", cpu_usage);

    let runtime = process.run_time();
    let hours = runtime / 3600;
    let minutes = (runtime % 3600) / 60;
    let seconds = runtime % 60;
    println!("\nProcess Runtime: {}h {}m {}s", hours, minutes, seconds);

    println!("Process ID: {}", pid);
    if let Some(parent) = process.parent() {
        println!("Parent PID: {}", parent);
    }

    println!("\nSystem Info:");
    println!(
        "  Total Memory: {:.2} GB",
        system.total_memory() as f64 / (1024.0 * 1024.0 * 1024.0)
    );
    println!(
        "  Used Memory:  {:.2} GB",
        system.used_memory() as f64 / (1024.0 * 1024.0 * 1024.0)
    );
    println!("  CPU Count:    {}", system.cpus().len());
    let load = System::load_average();
    println!("  Load Average: {:.2}", load.one);
    println!();

    Ok(())
}

pub async fn test_notification(config_path: &str, name: &str, status: &str) -> Result<()> {
    let normalized_name = normalize_monitor_name(name);
    let config = ConfigManager::load_config(config_path).await?;

    let monitor = config
        .monitors
        .get(&normalized_name)
        .ok_or_else(|| anyhow::anyhow!("Monitor '{}' not found", normalized_name))?;

    let client = Client::new();
    let notifier = DiscordNotifier::new(&monitor.webhook_url, &client);

    let display_name = monitor.get_display_name();

    match status.to_lowercase().as_str() {
        "up" => {
            notifier
                .send_operational(
                    &normalized_name,
                    display_name,
                    &monitor.endpoint,
                    200,
                    "0s",
                    monitor.role_id.as_deref(),
                )
                .await?;
            info!("Test 'up' notification sent for '{}'", normalized_name);
        }
        "down" => {
            notifier
                .send_unavailable(
                    &normalized_name,
                    display_name,
                    &monitor.endpoint,
                    0,
                    "Test failure - connection timeout",
                    monitor.role_id.as_deref(),
                )
                .await?;
            info!("Test 'down' notification sent for '{}'", normalized_name);
        }
        _ => {
            bail!("Status must be 'up' or 'down'");
        }
    }

    Ok(())
}

/// Detailed memory statistics from /proc/self/status (Linux only)
#[derive(Debug, Default)]
struct MemoryStats {
    vm_rss: u64,  // Resident set size (actual physical memory)
    vm_hwm: u64,  // Peak resident set size
    vm_size: u64, // Virtual memory size
    vm_peak: u64, // Peak virtual memory size
    vm_data: u64, // Data segment (heap)
    vm_stk: u64,  // Stack size
    vm_exe: u64,  // Text (code)
    vm_lib: u64,  // Shared libraries
    vm_swap: u64, // Swap used
}

/// Read detailed memory statistics from /proc/{pid}/status on Linux
#[allow(unused_variables)]
async fn read_proc_status_for_pid(pid: sysinfo::Pid) -> Option<MemoryStats> {
    #[cfg(target_os = "linux")]
    {
        use tokio::io::AsyncReadExt;

        let path = format!("/proc/{}/status", pid);
        let mut file = tokio::fs::File::open(&path).await.ok()?;
        let mut contents = String::new();
        file.read_to_string(&mut contents).await.ok()?;

        let mut stats = MemoryStats::default();

        for line in contents.lines() {
            if let Some(value) = line.strip_prefix("VmRSS:") {
                stats.vm_rss = parse_kb(value);
            } else if let Some(value) = line.strip_prefix("VmHWM:") {
                stats.vm_hwm = parse_kb(value);
            } else if let Some(value) = line.strip_prefix("VmSize:") {
                stats.vm_size = parse_kb(value);
            } else if let Some(value) = line.strip_prefix("VmPeak:") {
                stats.vm_peak = parse_kb(value);
            } else if let Some(value) = line.strip_prefix("VmData:") {
                stats.vm_data = parse_kb(value);
            } else if let Some(value) = line.strip_prefix("VmStk:") {
                stats.vm_stk = parse_kb(value);
            } else if let Some(value) = line.strip_prefix("VmExe:") {
                stats.vm_exe = parse_kb(value);
            } else if let Some(value) = line.strip_prefix("VmLib:") {
                stats.vm_lib = parse_kb(value);
            } else if let Some(value) = line.strip_prefix("VmSwap:") {
                stats.vm_swap = parse_kb(value);
            }
        }

        Some(stats)
    }

    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

#[cfg(target_os = "linux")]
fn parse_kb(s: &str) -> u64 {
    s.trim()
        .split_whitespace()
        .next()
        .and_then(|n| n.parse().ok())
        .unwrap_or(0)
}
