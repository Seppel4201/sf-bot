//! The two kinds of logins: an S&F account with all its characters, or a
//! classic account that exists on one server only.
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum AccountType {
    #[default]
    Sf,
    Local,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Account {
    pub name: String,
    #[serde(rename = "type", default)]
    pub typ: AccountType,
    /// Only for local accounts, e.g. "s1.sfgame.eu".
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub server: String,
}

/// What has to be sent to log in.
#[derive(Debug, PartialEq, Eq)]
pub enum Login<'a> {
    Sso { name: &'a str },
    Direct { name: &'a str, server: &'a str },
}

impl Account {
    pub fn sf(name: &str) -> Self {
        Self {
            name: name.into(),
            ..Self::default()
        }
    }

    /// Accepts what people copy from the address bar.
    pub fn normalized(mut self) -> Self {
        self.name = self.name.trim().to_string();
        let s = self.server.trim().to_lowercase();
        let s = s
            .strip_prefix("https://")
            .or(s.strip_prefix("http://"))
            .unwrap_or(&s);
        self.server = s.split('/').next().unwrap_or_default().to_string();
        self
    }

    /// Unique name, also the account name in the system keyring. The same
    /// local name can exist on several servers.
    pub fn id(&self) -> String {
        match self.typ {
            AccountType::Sf => self.name.clone(),
            AccountType::Local => format!("{}@{}", self.name, self.server),
        }
    }

    pub fn check(&self) -> Result<()> {
        let bad = |c: char| c.is_control() || c == '"' || c == '\\';
        ensure!(
            !self.name.is_empty() && !self.name.contains(bad) && !self.name.starts_with('-'),
            "the account name is empty or has characters that are not allowed"
        );
        match self.typ {
            AccountType::Sf => {
                ensure!(
                    self.server.is_empty(),
                    "an S&F account has no server of its own"
                );
            }
            // Keeps a typo from sending the password to a stranger.
            AccountType::Local => ensure!(
                self.server
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || ".-".contains(c))
                    && self.server.split('.').skip(1).any(|l| l == "sfgame"),
                "a local account needs its server, for example s1.sfgame.eu"
            ),
        }
        Ok(())
    }

    pub fn login(&self) -> Login<'_> {
        match self.typ {
            AccountType::Sf => Login::Sso { name: &self.name },
            AccountType::Local => Login::Direct {
                name: &self.name,
                server: &self.server,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn local(server: &str) -> Account {
        Account {
            name: "me".into(),
            typ: AccountType::Local,
            server: server.into(),
        }
        .normalized()
    }

    #[test]
    fn each_type_uses_its_own_login() {
        assert_eq!(Account::sf("me").login(), Login::Sso { name: "me" });
        assert_eq!(
            local("https://S1.sfgame.eu/index.php").login(),
            Login::Direct {
                name: "me",
                server: "s1.sfgame.eu"
            }
        );
    }

    #[test]
    fn ids_tell_servers_apart() {
        assert_eq!(Account::sf("me").id(), "me");
        assert_ne!(local("s1.sfgame.eu").id(), local("s2.sfgame.eu").id());
    }

    #[test]
    fn bad_accounts_are_refused() {
        local("s1.sfgame.eu").check().unwrap();
        Account::sf("me@example.com").check().unwrap();
        for server in [
            "",
            "example.com",
            "s1.sfgame.eu:80",
            "sfgame.evil",
            "a b.sfgame.eu",
        ] {
            assert!(local(server).check().is_err(), "{server}");
        }
        for name in ["", "-w", "a\"b", "a\nb"] {
            assert!(Account::sf(name).check().is_err(), "{name:?}");
        }
        let odd = Account {
            server: "s1.sfgame.eu".into(),
            ..Account::sf("me")
        };
        assert!(odd.check().is_err());
    }
}
