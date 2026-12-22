//! Global settings from config.toml. Every default is the safe choice.
use crate::{
    account::Account,
    mushrooms::{Mushrooms, Purse},
    settings::Settings,
    today::Today,
};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use sf_api::gamestate::GameState;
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
    /// Accounts whose characters rest until they are switched on again.
    pub paused_accounts: Vec<String>,
    /// Accounts that play as soon as the program starts, without a click.
    pub auto_accounts: Vec<String>,
    pub server: String,
    pub min_delay_secs: u64,
    pub max_delay_secs: u64,
    pub sleep_from_hour: u32,
    pub sleep_to_hour: u32,
    /// Limits for runs started in the GUI, 0 = none.
    pub limit_actions: u32,
    pub limit_minutes: u64,
    /// Old spelling of the limits, see `parse`.
    #[serde(skip_serializing)]
    pub max_actions: u32,
    #[serde(skip_serializing)]
    pub max_minutes: u64,
    pub gui_port: u16,
    /// Asks GitHub now and then if there is a newer release.
    pub update_check: bool,
    /// Reloads a character that goes round in circles, see `bot::watch`.
    pub watchdog: bool,
    pub watchdog_minutes: u32,
    pub watchdog_repeats: u32,
    /// The daemon looks at a character at least this often.
    pub daemon_check_minutes: u32,
    /// Every character plays on its own. Off: one after the other.
    pub parallel: bool,
    /// At most so many at the same time, 0 = all.
    pub max_parallel: u32,
    /// How the current character plays. Comes from characters/, not from here.
    #[serde(skip)]
    pub play: Settings,
    #[serde(skip)]
    pub mushrooms: Mushrooms,
    /// What is left of them today, see `for_now`.
    #[serde(skip)]
    pub purse: Purse,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            accounts: Vec::new(),
            username: String::new(),
            more_accounts: Vec::new(),
            paused_accounts: Vec::new(),
            auto_accounts: Vec::new(),
            server: String::new(),
            min_delay_secs: 3,
            max_delay_secs: 9,
            sleep_from_hour: 2,
            sleep_to_hour: 7,
            limit_actions: 0,
            limit_minutes: 0,
            max_actions: 0,
            max_minutes: 0,
            gui_port: 8787,
            update_check: true,
            watchdog: true,
            watchdog_minutes: 15,
            watchdog_repeats: 20,
            daemon_check_minutes: 30,
            parallel: true,
            max_parallel: 0,
            play: Settings::default(),
            mushrooms: Mushrooms::default(),
            purse: Purse::default(),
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
        // Every config had 25 and 20 in it. Only other numbers were a choice.
        let (actions, minutes) = (
            std::mem::take(&mut cfg.max_actions),
            std::mem::take(&mut cfg.max_minutes),
        );
        if cfg.limit_actions == 0 && actions != 25 {
            cfg.limit_actions = actions;
        }
        if cfg.limit_minutes == 0 && minutes != 20 {
            cfg.limit_minutes = minutes;
        }
        cfg.check()?;
        Ok(cfg)
    }

    /// With the silver to keep and the mushrooms that are left to spend.
    pub fn for_now(&self, today: &Today, gs: &GameState) -> Self {
        let mut cfg = self.clone();
        cfg.purse = Purse::new(&self.mushrooms, today, gs.character.mushrooms);
        cfg.play.silver_reserve = today.reserve(&cfg.play);
        cfg
    }

    /// So many characters may play at the same time.
    pub fn at_once(&self) -> usize {
        match (self.parallel, self.max_parallel) {
            (false, _) => 1,
            (true, 0) => usize::MAX,
            (true, n) => n as usize,
        }
    }

    /// For characters without a file of their own.
    pub fn first_account(&self) -> String {
        self.accounts.first().map(Account::id).unwrap_or_default()
    }

    pub fn account(&self, id: &str) -> Option<&Account> {
        self.accounts.iter().find(|a| a.id() == id)
    }

    pub fn is_paused(&self, account: &str) -> bool {
        self.paused_accounts.iter().any(|a| a == account)
    }

    pub fn is_auto(&self, account: &str) -> bool {
        self.auto_accounts.iter().any(|a| a == account)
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
        anyhow::ensure!(
            self.max_parallel <= 100,
            "at most 100 characters can play at the same time"
        );
        anyhow::ensure!(self.gui_port >= 1024, "the port must be 1024-65535");
        anyhow::ensure!(
            (10..=240).contains(&self.daemon_check_minutes),
            "the daemon must check every 10-240 minutes"
        );
        anyhow::ensure!(
            (5..=240).contains(&self.watchdog_minutes)
                && (5..=200).contains(&self.watchdog_repeats),
            "the watchdog needs 5-240 minutes and 5-200 repeats"
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::account::AccountType;

    #[test]
    fn old_standard_limits_are_gone_and_chosen_ones_stay() {
        let limits = |raw: &str| {
            let cfg = Config::parse(raw).unwrap();
            (cfg.limit_actions, cfg.limit_minutes)
        };
        assert_eq!(limits(""), (0, 0));
        assert_eq!(limits("max_actions = 25\nmax_minutes = 20"), (0, 0));
        assert_eq!(limits("max_actions = 80\nmax_minutes = 20"), (80, 0));
        assert_eq!(limits("max_minutes = 5\nlimit_minutes = 9"), (0, 9));
    }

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
        assert!(cfg.accounts.is_empty() && cfg.mushrooms.per_day == 0);
        // Old files still have these switches. They allow nothing any more.
        let old =
            Config::parse("dry_run = true\nspend_mushrooms = true\nmin_delay_secs = 4").unwrap();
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
