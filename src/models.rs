use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    pub monitors: HashMap<String, Monitor>,
    #[serde(skip)]
    pub version: u64,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            monitors: HashMap::new(),
            version: 0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Monitor {
    pub name: String,
    pub endpoint: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bearer_token: Option<String>,
    pub status_range: StatusRange,
    pub interval: u64,
    pub retries: u32,
    pub timeout: u64,
    pub webhook_url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub role_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected_response: Option<String>,
}

impl Monitor {
    /// Get the display name for Discord notifications (supports spaces and caps)
    /// Falls back to the normalized name if display_name is not set
    pub fn get_display_name(&self) -> &str {
        self.display_name.as_deref().unwrap_or(&self.name)
    }
}

#[derive(Debug, Clone, Copy)]
pub enum StatusRange {
    Range2xx,
    Range3xx,
    Range4xx,
}

impl Serialize for StatusRange {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_str(self.to_str())
    }
}

impl<'de> Deserialize<'de> for StatusRange {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let s = String::deserialize(deserializer)?;
        Self::from_str(&s).map_err(serde::de::Error::custom)
    }
}

impl StatusRange {
    pub fn from_str(s: &str) -> anyhow::Result<Self> {
        match s {
            "2xx" => Ok(StatusRange::Range2xx),
            "3xx" => Ok(StatusRange::Range3xx),
            "4xx" => Ok(StatusRange::Range4xx),
            _ => Err(anyhow::anyhow!("Invalid status range: {}", s)),
        }
    }

    pub fn to_str(&self) -> &'static str {
        match self {
            StatusRange::Range2xx => "2xx",
            StatusRange::Range3xx => "3xx",
            StatusRange::Range4xx => "4xx",
        }
    }

    pub fn is_acceptable(&self, status: u16) -> bool {
        match self {
            StatusRange::Range2xx => status >= 200 && status < 300,
            StatusRange::Range3xx => status >= 300 && status < 400,
            StatusRange::Range4xx => status >= 400 && status < 500,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DowntimeData {
    pub endpoint: String,
    pub status: String,
    pub status_code: u16,
    pub downtime: DowntimeInfo,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub uptime: Option<UptimeInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DowntimeInfo {
    pub started_at: String,
    pub last_checked: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UptimeInfo {
    pub last_up_at: String,
}

pub type DowntimeStore = HashMap<String, DowntimeData>;
