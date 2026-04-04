use crate::config::ConfigManager;
use crate::discord::DiscordNotifier;
use crate::models::{DowntimeData, DowntimeInfo, Monitor};
use anyhow::Result;
use chrono::Utc;
use reqwest::Client;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::RwLock;
use tokio::time::sleep;
use tracing::{debug, error, info, warn};

pub struct MonitorDaemon {
    config_manager: Arc<RwLock<ConfigManager>>,
    client: Client,
    monitor_states: HashMap<String, MonitorState>,
}

#[derive(Clone, Debug)]
struct MonitorState {
    is_down: bool,
    consecutive_failures: u32,
    #[allow(dead_code)]
    last_check: Option<chrono::DateTime<chrono::Utc>>,
}

impl MonitorDaemon {
    pub fn new(config_manager: Arc<RwLock<ConfigManager>>) -> Self {
        // Use HTTP/1.1 only to avoid HTTP/2 stream limit issues
        // and reduce overhead for simple health checks
        let client = Client::builder()
            .timeout(Duration::from_secs(60))
            .http1_only()
            .pool_max_idle_per_host(10)
            .build()
            .expect("Failed to create HTTP client");

        Self {
            config_manager,
            client,
            monitor_states: HashMap::new(),
        }
    }

    pub async fn run(mut self) -> Result<()> {
        info!("Monitor daemon started");

        // Initialize states for existing monitors
        {
            let config = self.config_manager.read().await.get_config().clone();
            for name in config.monitors.keys() {
                self.monitor_states.insert(
                    name.clone(),
                    MonitorState {
                        is_down: false,
                        consecutive_failures: 0,
                        last_check: None,
                    },
                );
            }
        }

        // Check for existing downtime entries and restore state
        self.restore_downtime_state().await?;

        loop {
            // Check for config changes and reload if needed
            let config_reloaded = {
                let mut config_manager = self.config_manager.write().await;
                config_manager.check_and_reload_config().await?
            };

            if config_reloaded {
                // Update states for new monitors
                let config = self.config_manager.read().await.get_config().clone();
                for name in config.monitors.keys() {
                    if !self.monitor_states.contains_key(name) {
                        self.monitor_states.insert(
                            name.clone(),
                            MonitorState {
                                is_down: false,
                                consecutive_failures: 0,
                                last_check: None,
                            },
                        );
                    }
                }
                // Clean up removed monitors
                let removed: Vec<String> = self
                    .monitor_states
                    .keys()
                    .filter(|name| !config.monitors.contains_key(name.as_str()))
                    .cloned()
                    .collect();

                self.monitor_states
                    .retain(|name, _| config.monitors.contains_key(name));

                // Also clean up orphaned downtime entries for removed monitors
                if !removed.is_empty() {
                    let mut config_manager = self.config_manager.write().await;
                    for name in &removed {
                        if let Err(e) = config_manager.remove_downtime(name).await {
                            error!("Failed to clean up downtime entry for removed monitor '{}': {}", name, e);
                        }
                    }
                    info!("Cleaned up {} removed monitor(s)", removed.len());
                }
            }

            // Get current config
            let monitors = {
                let config_manager = self.config_manager.read().await;
                config_manager.get_config().monitors.clone()
            };

            // Check each monitor sequentially
            for (name, monitor) in &monitors {
                // Check if interval has passed since last check
                let should_check = if let Some(state) = self.monitor_states.get(name) {
                    if let Some(last) = state.last_check {
                        last + Duration::from_secs(monitor.interval) <= Utc::now()
                    } else {
                        true
                    }
                } else {
                    true
                };

                if should_check {
                    if let Err(e) = self.check_monitor(name, monitor).await {
                        error!("Error checking monitor '{}': {}", name, e);
                    }

                    // Small delay between checks to be respectful
                    sleep(Duration::from_millis(100)).await;
                }
            }

            // Sleep less since we might not check all monitors each iteration
            sleep(Duration::from_millis(500)).await;
        }
    }

    async fn restore_downtime_state(&mut self) -> Result<()> {
        let downtime_store = {
            let config_manager = self.config_manager.read().await;
            config_manager.get_downtime_store().clone()
        };

        for (name, entry) in &downtime_store {
            if let Some(state) = self.monitor_states.get_mut(name) {
                if entry.status == "down" {
                    state.is_down = true;
                    info!("Restored down state for '{}' from downtime.json", name);
                }
            }
        }

        Ok(())
    }

    async fn check_monitor(&mut self, name: &str, monitor: &Monitor) -> Result<()> {
        let mut request = self
            .client
            .get(&monitor.endpoint)
            .timeout(Duration::from_secs(monitor.timeout));

        // Add bearer token if present
        if let Some(token) = &monitor.bearer_token {
            request = request.header("Authorization", format!("Bearer {}", token));
        }

        let _start_time = Utc::now();
        debug!("Checking uptime for monitor '{}' at endpoint '{}'", name, monitor.endpoint);
        let response = request.send().await;
        let check_time = Utc::now();

        // Determine health status and extract info
        let (is_healthy, failure_reason, status_code) = match response {
            Ok(resp) => {
                let status = resp.status().as_u16();
                let is_acceptable = monitor.status_range.is_acceptable(status);

                if !is_acceptable {
                    let reason = format!(
                        "HTTP {} {}",
                        status,
                        resp.status().canonical_reason().unwrap_or("Unknown")
                    );
                    (false, reason, status)
                } else if let Some(expected) = &monitor.expected_response {
                    match resp.text().await {
                        Ok(body_content) => {
                            if !body_content.contains(expected) {
                                (false, format!("Response body missing expected content: {}", expected), status)
                            } else {
                                (true, String::new(), status)
                            }
                        }
                        Err(e) => {
                            (false, format!("Failed to read response body: {}", e), status)
                        }
                    }
                } else {
                    (true, String::new(), status)
                }
            }
            Err(e) => {
                let reason = if e.is_timeout() {
                    "Connection timeout".to_string()
                } else if e.is_connect() {
                    "Connection failed".to_string()
                } else {
                    format!("Request error: {}", e)
                };
                (false, reason, 0)
            }
        };

        // Get state before modifying
        let state = self
            .monitor_states
            .get(name)
            .ok_or_else(|| anyhow::anyhow!("Monitor state not found for '{}'", name))?
            .clone();

        let was_down = state.is_down;

        let new_state = if is_healthy {
            // Monitor is up
            let mut recovered = true;
            if was_down {
                // It was down, now it's up - send recovery notification with current status
                match self.handle_recovery(name, monitor, status_code).await {
                    Ok(fully_recovered) => {
                        recovered = fully_recovered;
                        if !fully_recovered {
                            warn!("Recovery notification failed for '{}', will retry next check", name);
                        }
                    }
                    Err(e) => {
                        error!("Failed to handle recovery for '{}': {}", name, e);
                        recovered = false;
                    }
                }
            }

            MonitorState {
                is_down: !recovered,
                consecutive_failures: 0,
                last_check: Some(check_time),
            }
        } else {
            // Monitor is down
            let new_failures = state.consecutive_failures + 1;

            if new_failures >= monitor.retries && !was_down {
                // Mark as down and send notification
                if let Err(e) = self.handle_downtime(name, monitor, &failure_reason, status_code, check_time)
                    .await
                {
                    error!("Failed to handle downtime for '{}': {}", name, e);
                }
            } else if was_down {
                // Already down, update last checked time
                let timestamp = check_time.to_rfc3339();
                let mut config_manager = self.config_manager.write().await;
                if let Err(e) = config_manager.update_last_checked(name, timestamp).await {
                    error!("Failed to update last_checked for '{}': {}", name, e);
                }
            }

            MonitorState {
                is_down: new_failures >= monitor.retries || was_down,
                consecutive_failures: new_failures,
                last_check: Some(check_time),
            }
        };

        // Update state
        self.monitor_states.insert(name.to_string(), new_state);

        Ok(())
    }

    async fn handle_downtime(
        &mut self,
        name: &str,
        monitor: &Monitor,
        failure_reason: &str,
        status_code: u16,
        timestamp: chrono::DateTime<chrono::Utc>,
    ) -> Result<()> {
        let timestamp_str = timestamp.to_rfc3339();

        // Write to downtime.json
        let downtime_data = DowntimeData {
            endpoint: monitor.endpoint.clone(),
            status: "down".to_string(),
            status_code,
            downtime: DowntimeInfo {
                started_at: timestamp_str.clone(),
                last_checked: timestamp_str.clone(),
                reason: failure_reason.to_string(),
            },
            uptime: None,
        };

        {
            let mut config_manager = self.config_manager.write().await;
            config_manager.add_downtime(name, downtime_data).await?;
        }

        // Send Discord notification
        let notifier = DiscordNotifier::new(&monitor.webhook_url, &self.client);
        let display_name = monitor.get_display_name();
        if let Err(e) = notifier
            .send_unavailable(
                name,
                display_name,
                &monitor.endpoint,
                status_code,
                failure_reason,
                monitor.role_id.as_deref(),
            )
            .await
        {
            error!("Failed to send Discord notification for '{}': {}", name, e);
        }

        info!("Downtime detected for '{}'", name);
        Ok(())
    }

    /// Returns Ok(true) if recovery was fully handled (notification sent + downtime entry removed).
    /// Returns Ok(false) if notification failed — caller should keep is_down=true to retry.
    async fn handle_recovery(&mut self, name: &str, monitor: &Monitor, current_status_code: u16) -> Result<bool> {
        let recovery_time = Utc::now();

        // Get downtime start time
        let started_at = {
            let config_manager = self.config_manager.read().await;
            if let Some(entry) = config_manager.get_downtime_store().get(name) {
                chrono::DateTime::parse_from_rfc3339(&entry.downtime.started_at)
                    .map_err(|e| anyhow::anyhow!("Failed to parse downtime start time: {}", e))?
                    .with_timezone(&chrono::Utc)
            } else {
                // No downtime entry found — nothing to clean up, treat as recovered
                return Ok(true);
            }
        };

        // Calculate downtime duration
        let duration = recovery_time.signed_duration_since(started_at);
        let duration_str = format_duration(&duration);

        // Send Discord notification with CURRENT status code (not the one that caused downtime)
        let notifier = DiscordNotifier::new(&monitor.webhook_url, &self.client);
        let display_name = monitor.get_display_name();
        let success = match notifier
            .send_operational(
                name,
                display_name,
                &monitor.endpoint,
                current_status_code,
                &duration_str,
                monitor.role_id.as_deref(),
            )
            .await
        {
            Ok(s) => s,
            Err(e) => {
                error!("Failed to send recovery notification for '{}': {}", name, e);
                return Ok(false);
            }
        };

        if success {
            // Remove from downtime.json only after successful notification
            let mut config_manager = self.config_manager.write().await;
            config_manager.remove_downtime(name).await?;
            info!(
                "Recovery notification sent for '{}' (downtime: {})",
                name, duration_str
            );
            Ok(true)
        } else {
            warn!(
                "Failed to send recovery notification for '{}' - keeping downtime entry",
                name
            );
            Ok(false)
        }
    }
}

fn format_duration(duration: &chrono::Duration) -> String {
    let total_seconds = duration.num_seconds();

    if total_seconds < 60 {
        format!("{}s", total_seconds)
    } else if total_seconds < 3600 {
        let minutes = total_seconds / 60;
        let seconds = total_seconds % 60;
        format!("{}m {}s", minutes, seconds)
    } else {
        let hours = total_seconds / 3600;
        let minutes = (total_seconds % 3600) / 60;
        if minutes > 0 {
            format!("{}h {}m", hours, minutes)
        } else {
            format!("{}h", hours)
        }
    }
}
