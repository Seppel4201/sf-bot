//! Global settings from config.toml. Every default is the safe choice.
use crate::settings::Settings;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct Config {
    pub username: String,
    /// More S&F accounts. Each needs its own keychain entry.
    pub more_accounts: Vec<String>,
    pub server: String,
    pub spend_mushrooms: bool,
    pub max_beers_with_mushrooms: u8,
    pub allow_dragon: bool,
    pub dry_run: bool,
    pub min_delay_secs: u64,
    pub max_delay_secs: u64,
    pub sleep_from_hour: u32,
    pub sleep_to_hour: u32,
    /// How the current character plays. Comes from characters/, not from here.
    #[serde(skip)]
    pub play: Settings,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            username: String::new(),
            more_accounts: Vec::new(),
            server: String::new(),
            spend_mushrooms: false,
            max_beers_with_mushrooms: 0,
            allow_dragon: false,
            dry_run: true,
            min_delay_secs: 3,
            max_delay_secs: 9,
            sleep_from_hour: 2,
            sleep_to_hour: 7,
            play: Settings::default(),
        }
    }
}

impl Config {
    pub fn load() -> Result<Self> {
        let raw = fs::read_to_string("config.toml")
            .context("config.toml missing: copy config.example.toml")?;
        let cfg: Self = toml::from_str(&raw)?;
        cfg.check()?;
        Ok(cfg)
    }

    pub fn accounts(&self) -> Vec<&str> {
        let mut all = vec![self.username.as_str()];
        for a in &self.more_accounts {
            if !a.is_empty() && !all.contains(&a.as_str()) {
                all.push(a);
            }
        }
        all
    }

    pub fn check(&self) -> Result<()> {
        anyhow::ensure!(!self.username.is_empty(), "username missing in config.toml");
        anyhow::ensure!(
            self.min_delay_secs >= 3 && self.max_delay_secs >= self.min_delay_secs,
            "delays must satisfy 3 <= min_delay_secs <= max_delay_secs"
        );
        anyhow::ensure!(
            self.sleep_from_hour < 24 && self.sleep_to_hour < 24,
            "sleep hours must be 0-23"
        );
        Ok(())
    }
}
