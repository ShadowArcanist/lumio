use anyhow::Result;
use reqwest::Client;
use serde_json::json;
use tracing::{error, info};

pub struct DiscordNotifier<'a> {
    webhook_url: String,
    client: &'a Client,
}

impl<'a> DiscordNotifier<'a> {
    pub fn new(webhook_url: &str, client: &'a Client) -> Self {
        Self {
            webhook_url: webhook_url.to_string(),
            client,
        }
    }

    fn get_timestamp() -> String {
        let now = chrono::Utc::now();
        let unix_timestamp = now.timestamp();
        format!("<t:{}:F> (<t:{}:R>)", unix_timestamp, unix_timestamp)
    }

    pub async fn send_operational(
        &self,
        monitor_name: &str,
        display_name: &str,
        endpoint: &str,
        status_code: u16,
        downtime_duration: &str,
        role_id: Option<&str>,
    ) -> Result<bool> {
        let description = format!(
            "- **Target:** {}\n- **Status Code:** {}\n- **Downtime:** {}\n- **Noticed at:** {}",
            endpoint,
            status_code,
            downtime_duration,
            Self::get_timestamp()
        );

        let mut content = String::new();
        if let Some(role) = role_id {
            content = format!("<@&{}>", role);
        }

        let embed = json!({
            "title": format!("{} is Operational", display_name),
            "description": description,
            "color": 3066993
        });

        let payload = json!({
            "content": content,
            "embeds": [embed]
        });

        let response = self
            .client
            .post(&self.webhook_url)
            .json(&payload)
            .send()
            .await?;

        let success = response.status().is_success();
        if success {
            info!(
                "Discord operational notification sent for '{}'",
                monitor_name
            );
        } else {
            error!(
                "Failed to send Discord notification for '{}': HTTP {}",
                monitor_name,
                response.status()
            );
        }

        Ok(success)
    }

    pub async fn send_unavailable(
        &self,
        monitor_name: &str,
        display_name: &str,
        endpoint: &str,
        status_code: u16,
        failure_reason: &str,
        role_id: Option<&str>,
    ) -> Result<bool> {
        let description = format!(
            "- **Target:** {}\n- **Status Code:** {}\n- **Failure reason:** {}\n- **Noticed at:** {}",
            endpoint,
            status_code,
            failure_reason,
            Self::get_timestamp()
        );

        let mut content = String::new();
        if let Some(role) = role_id {
            content = format!("<@&{}>", role);
        }

        let embed = json!({
            "title": format!("{} is Unavailable", display_name),
            "description": description,
            "color": 15158332
        });

        let payload = json!({
            "content": content,
            "embeds": [embed]
        });

        let response = self
            .client
            .post(&self.webhook_url)
            .json(&payload)
            .send()
            .await?;

        let success = response.status().is_success();
        if success {
            info!(
                "Discord unavailable notification sent for '{}'",
                monitor_name
            );
        } else {
            error!(
                "Failed to send Discord notification for '{}': HTTP {}",
                monitor_name,
                response.status()
            );
        }

        Ok(success)
    }

    pub async fn test_webhook(&self) -> Result<bool> {
        let embed = json!({
            "title": "Webhook Test",
            "description": "This is a test notification from the uptime monitor.",
            "color": 3447003
        });

        let payload = json!({
            "embeds": [embed]
        });

        let response = self
            .client
            .post(&self.webhook_url)
            .json(&payload)
            .send()
            .await?;

        Ok(response.status().is_success())
    }
}
