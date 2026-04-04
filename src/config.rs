use crate::models::{Config, DowntimeData, DowntimeStore};
use anyhow::Result;
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use std::collections::HashMap;
use std::path::Path;
use tokio::fs;
use tokio::sync::mpsc;
use tracing::{error, info};

/// Ensure data directory and files exist on startup
pub async fn ensure_data_files(config_path: &str, downtime_path: &str) -> Result<()> {
    // Extract directory from paths
    let config_dir = Path::new(config_path)
        .parent()
        .unwrap_or(Path::new("/data"));
    let downtime_dir = Path::new(downtime_path)
        .parent()
        .unwrap_or(Path::new("/data"));

    // Create directories if they don't exist
    if !config_dir.exists() {
        info!("Creating config directory: {:?}", config_dir);
        fs::create_dir_all(config_dir).await?;
    }
    if !downtime_dir.exists() {
        info!("Creating downtime directory: {:?}", downtime_dir);
        fs::create_dir_all(downtime_dir).await?;
    }

    // Create config file if it doesn't exist
    if !Path::new(config_path).exists() {
        info!("Creating empty config file: {}", config_path);
        let default_config = Config::default();
        let content = serde_json::to_string_pretty(&default_config)?;
        fs::write(config_path, content).await?;
    }

    // Create downtime file if it doesn't exist
    if !Path::new(downtime_path).exists() {
        info!("Creating empty downtime file: {}", downtime_path);
        let empty_store: DowntimeStore = HashMap::new();
        let content = serde_json::to_string_pretty(&empty_store)?;
        fs::write(downtime_path, content).await?;
    }

    Ok(())
}

pub struct ConfigManager {
    config_path: String,
    downtime_path: String,
    config: Config,
    downtime_store: DowntimeStore,
    _watcher: Option<RecommendedWatcher>,
    config_tx: mpsc::Sender<()>,
    config_rx: Option<mpsc::Receiver<()>>,
    needs_reload: bool,
}

impl ConfigManager {
    pub async fn new(config_path: &str, downtime_path: &str) -> Result<Self> {
        // Create config file with default empty config if it doesn't exist
        let config = match Self::load_config(config_path).await {
            Ok(config) => config,
            Err(_) => {
                let default_config = Config::default();
                if let Err(e) = Self::save_config(config_path, &default_config).await {
                    error!("Failed to create config file: {}", e);
                }
                default_config
            }
        };

        // Create downtime file with default empty store if it doesn't exist
        let downtime_store = match Self::load_downtime(downtime_path).await {
            Ok(store) => store,
            Err(_) => {
                let default_store = HashMap::new();
                if let Err(e) = Self::save_downtime_to_path(downtime_path, &default_store).await {
                    error!("Failed to create downtime file: {}", e);
                }
                default_store
            }
        };

        let (config_tx, config_rx) = mpsc::channel(10);

        let mut manager = Self {
            config_path: config_path.to_string(),
            downtime_path: downtime_path.to_string(),
            config,
            downtime_store,
            _watcher: None,
            config_tx,
            config_rx: Some(config_rx),
            needs_reload: false,
        };

        // Set up file watcher for config
        manager.setup_watcher()?;

        Ok(manager)
    }

    pub async fn save_downtime_to_path(path: &str, store: &DowntimeStore) -> Result<()> {
        let content = serde_json::to_string_pretty(store)?;
        fs::write(path, content).await?;
        Ok(())
    }

    pub fn setup_watcher(&mut self) -> Result<()> {
        let config_path = self.config_path.clone();
        let tx = self.config_tx.clone();

        let watcher =
            notify::recommended_watcher(move |res: Result<Event, notify::Error>| match res {
                Ok(event) => {
                    if event.kind.is_modify() {
                        let _ = tx.try_send(());
                    }
                }
                Err(e) => {
                    error!("Config watcher error: {}", e);
                }
            })?;

        self._watcher = Some(watcher);

        if let Some(ref mut watcher) = self._watcher {
            // Only watch if file exists
            if Path::new(&config_path).exists() {
                if let Err(e) = watcher.watch(Path::new(&config_path), RecursiveMode::NonRecursive)
                {
                    error!("Failed to setup config watcher: {}", e);
                }
            }
        }

        Ok(())
    }

    pub async fn load_config(path: &str) -> Result<Config> {
        match fs::read_to_string(path).await {
            Ok(content) => {
                let config: Config = serde_json::from_str(&content)?;
                Ok(config)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                Ok(Config::default())
            }
            Err(e) => {
                Err(anyhow::anyhow!("Failed to read config file '{}': {}", path, e))
            }
        }
    }

    pub async fn save_config(path: &str, config: &Config) -> Result<()> {
        let content = serde_json::to_string_pretty(config)?;
        fs::write(path, content).await?;
        Ok(())
    }

    pub async fn load_downtime(path: &str) -> Result<DowntimeStore> {
        match fs::read_to_string(path).await {
            Ok(content) => {
                let store: DowntimeStore = serde_json::from_str(&content)?;
                Ok(store)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(HashMap::new()),
            Err(e) => {
                Err(anyhow::anyhow!("Failed to read downtime file '{}': {}", path, e))
            }
        }
    }

    pub async fn save_downtime(&self) -> Result<()> {
        let content = serde_json::to_string_pretty(&self.downtime_store)?;
        fs::write(&self.downtime_path, content).await?;
        Ok(())
    }

    pub fn get_config(&self) -> &Config {
        &self.config
    }

    pub fn get_downtime_store(&self) -> &DowntimeStore {
        &self.downtime_store
    }

    pub fn get_downtime_store_mut(&mut self) -> &mut DowntimeStore {
        &mut self.downtime_store
    }

    pub async fn add_downtime(&mut self, name: &str, data: DowntimeData) -> Result<()> {
        self.downtime_store.insert(name.to_string(), data);
        self.save_downtime().await?;
        Ok(())
    }

    pub async fn remove_downtime(&mut self, name: &str) -> Result<()> {
        self.downtime_store.remove(name);
        self.save_downtime().await?;
        Ok(())
    }

    pub async fn update_last_checked(&mut self, name: &str, timestamp: String) -> Result<()> {
        if let Some(entry) = self.downtime_store.get_mut(name) {
            entry.downtime.last_checked = timestamp;
            self.save_downtime().await?;
        }
        Ok(())
    }

    pub async fn check_and_reload_config(&mut self) -> Result<bool> {
        let mut reloaded = false;

        // Check if there's a pending config update signal
        if let Some(rx) = &mut self.config_rx {
            while let Ok(_) = rx.try_recv() {
                self.needs_reload = true;
            }
        }

        if self.needs_reload {
            info!("Config file changed, reloading...");
            match Self::load_config(&self.config_path).await {
                Ok(new_config) => {
                    self.config = new_config;
                    self.needs_reload = false;
                    reloaded = true;
                    info!("Config reloaded successfully");
                }
                Err(e) => {
                    error!("Failed to reload config: {}", e);
                    self.needs_reload = false;
                }
            }
        }

        Ok(reloaded)
    }

    pub fn check_config_update(&mut self) -> bool {
        self.needs_reload
    }
}
