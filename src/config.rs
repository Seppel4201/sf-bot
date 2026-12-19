//! Global settings from config.toml. Every default is the safe choice.
use crate::{account::Account, settings::Settings};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct Config {
    pub accounts: Vec<Account>,
    /// Old spelling of S&F accounts. `parse` moves them to `accounts`.
    #[serde(skip_serializing)]
    pub username: String,
    #[serde(skip_serializing)]
    pub more_accounts: Vec<String>,
    pub server: String,
    pub spend_mushrooms: bool,
    pub max_beers_with_mushrooms: u8,
    pub allow_dragon: bool,
    pub min_delay_secs: u64,
    pub max_delay_secs: u64,
    pub sleep_from_hour: u32,
    pub sleep_to_hour: u32,
    /// Limits for runs started in the GUI, 0 = none.
    pub max_actions: u32,
    pub max_minutes: u64,
    pub gui_port: u16,
    /// The daemon looks at a character at least this often.
    pub daemon_check_minutes: u32,
    /// How the current character plays. Comes from characters/, not from here.
    #[serde(skip)]
    pub play: Settings,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            accounts: Vec::new(),
            username: String::new(),
            more_accounts: Vec::new(),
            server: String::new(),
            spend_mushrooms: false,
            max_beers_with_mushrooms: 0,
            allow_dragon: false,
            min_delay_secs: 3,
            max_delay_secs: 9,
            sleep_from_hour: 2,
            sleep_to_hour: 7,
            max_actions: 25,
            max_minutes: 20,
            gui_port: 8787,
            daemon_check_minutes: 30,
            play: Settings::default(),
        }
    }
}

impl Config {
    pub fn load() -> Result<Self> {
        let raw = fs::read_to_string("config.toml")
            .context("config.toml missing: copy config.example.toml")?;
        Self::parse(&raw)
    }

    pub fn parse(raw: &str) -> Result<Self> {
        let mut cfg: Self = toml::from_str(raw)?;
        let old = std::iter::once(std::mem::take(&mut cfg.username))
            .chain(std::mem::take(&mut cfg.more_accounts))
            .filter(|name| !name.is_empty())
            .map(|name| Account::sf(&name));
        let mut all: Vec<Account> = Vec::new();
        for a in old.chain(std::mem::take(&mut cfg.accounts)) {
            let a = a.normalized();
            if !all.iter().any(|x| x.id() == a.id()) {
                all.push(a);
            }
        }
        cfg.accounts = all;
        cfg.check()?;
        Ok(cfg)
    }

    /// For characters without a file of their own.
    pub fn first_account(&self) -> String {
        self.accounts.first().map(Account::id).unwrap_or_default()
    }

    pub fn account(&self, id: &str) -> Option<&Account> {
        self.accounts.iter().find(|a| a.id() == id)
    }

    pub fn check(&self) -> Result<()> {
        for a in &self.accounts {
            a.check()?;
        }
        anyhow::ensure!(
            self.min_delay_secs >= 3 && self.max_delay_secs >= self.min_delay_secs,
            "delays must satisfy 3 <= min_delay_secs <= max_delay_secs"
        );
        anyhow::ensure!(
            self.sleep_from_hour < 24 && self.sleep_to_hour < 24,
            "sleep hours must be 0-23"
        );
        anyhow::ensure!(self.gui_port >= 1024, "the port must be 1024-65535");
        anyhow::ensure!(
            (10..=240).contains(&self.daemon_check_minutes),
            "the daemon must check every 10-240 minutes"
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::account::AccountType;

    #[test]
    fn reads_both_account_types_and_the_old_spelling() {
        let cfg = Config::parse(
            r#"
            username = "first"
            more_accounts = ["second", "first"]
            [[accounts]]
            name = "third"
            type = "sf"
            [[accounts]]
            name = "fourth"
            type = "local"
            server = "https://s1.sfgame.eu/"
            "#,
        )
        .unwrap();
        let ids: Vec<_> = cfg.accounts.iter().map(Account::id).collect();
        assert_eq!(ids, ["first", "second", "third", "fourth@s1.sfgame.eu"]);
        assert_eq!(
            cfg.account("fourth@s1.sfgame.eu").unwrap().typ,
            AccountType::Local
        );
        assert!(cfg.account("fourth").is_none());
    }

    #[test]
    fn an_empty_config_is_fine_and_safe() {
        let cfg = Config::parse("").unwrap();
        assert!(cfg.accounts.is_empty() && !cfg.spend_mushrooms);
        // Old files still have this switch.
        let old = Config::parse("dry_run = true\nmin_delay_secs = 4").unwrap();
        assert_eq!(old.min_delay_secs, 4);
    }

    #[test]
    fn broken_accounts_are_refused() {
        for raw in [
            "[[accounts]]\nname = \"a\"\ntype = \"local\"",
            "[[accounts]]\nname = \"a\"\ntype = \"steam\"",
            "[[accounts]]\ntype = \"sf\"",
        ] {
            assert!(Config::parse(raw).is_err(), "{raw}");
        }
    }
}
