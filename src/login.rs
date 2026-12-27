//! Logs in to an account and says in plain words why it did not work. The last
//! result of each account is kept in logs/logins.json for the GUI.
use crate::account::{Account, AccountType, Login};
use crate::player::Player;
use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};
use sf_api::{error::SFError, sso::SFAccount};
use std::{collections::BTreeMap, fs, time::Duration};

const FILE: &str = "logs/logins.json";
const LOGIN_SERVICE: &str = "https://sso.playa-games.com/json/login\
    ?client_id=i43nwwnmfc5tced4jtuk4auuygqghud2yopx&auth_type=access_token";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem {
    /// The server does not say which of the two is wrong.
    Credentials,
    /// A local account on a server that does not answer.
    Server(String),
    /// The server answers, but with an error of its own.
    Trouble,
    Network,
    NoCharacters,
    LoggedOut,
    /// The password store of the system is locked or not there yet.
    Keyring,
    /// Another login ended the session while the bot played.
    Conflict,
    /// Too many errors in a row while the bot played.
    Errors,
    Other(String),
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Credentials => "wrong username or password",
            Self::Server(s) => {
                return write!(f, "the server {s} does not exist or can not be reached")
            }
            Self::Trouble => "the game server has trouble, try again later",
            Self::Network => "no connection, check your internet",
            Self::NoCharacters => "the login works, but the account has no characters",
            Self::LoggedOut => "the account is logged out",
            Self::Keyring => "the password store of the system does not answer",
            Self::Conflict => "another login is active",
            Self::Errors => "server errors keep coming, stopping",
            Self::Other(e) => return write!(f, "the login failed: {e}"),
        })
    }
}
impl std::error::Error for Problem {}

impl Problem {
    /// Gets better by itself. The rest needs the user.
    pub fn passes(&self) -> bool {
        !matches!(
            self,
            Self::Credentials | Self::NoCharacters | Self::LoggedOut
        )
    }
}

/// Who still answers after a failed login.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reach {
    Up,
    /// Answers with an error of its own, or only other servers answer.
    Down,
    Offline,
}

/// The library reports a refused S&F login and a dead network as the same
/// `ConnectionError`, so `reach` has to tell them apart.
fn explain(account: &Account, error: &SFError, reach: Reach) -> Problem {
    match (error, account.typ, reach) {
        (SFError::ConnectionError, _, Reach::Offline) => Problem::Network,
        (SFError::ConnectionError, AccountType::Sf, Reach::Up) => Problem::Credentials,
        (SFError::ConnectionError, AccountType::Local, Reach::Down) => {
            Problem::Server(account.server.clone())
        }
        (SFError::ConnectionError, ..) => Problem::Trouble,
        (SFError::ServerError(text), ..) if is_refusal(text) => Problem::Credentials,
        (SFError::ServerError(text), ..) => Problem::Other(text.clone()),
        // The whole answer can be in here, it does not belong in a message.
        (SFError::ParsingError(_) | SFError::NestedError(_), ..) => {
            Problem::Other("the answer of the server was not understood".into())
        }
        (e, ..) => Problem::Other(e.to_string()),
    }
}

fn is_refusal(text: &str) -> bool {
    let text = text.to_lowercase();
    ["pass", "player not found", "user not found", "credentials"]
        .iter()
        .any(|t| text.contains(t))
}

/// Asks without any name or password, so this is never a second wrong login.
async fn reach(account: &Account) -> Reach {
    let client = reqwest::Client::builder().timeout(Duration::from_secs(15));
    let Ok(client) = client.build() else {
        return Reach::Offline;
    };
    let service = client
        .post(LOGIN_SERVICE)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .header("Accept", "application/json")
        .body("username=&password=");
    if account.typ == AccountType::Local {
        let url = format!("https://{}/", account.server);
        return match client.get(url).send().await {
            Ok(_) => Reach::Up,
            Err(_) if service.send().await.is_ok() => Reach::Down,
            Err(_) => Reach::Offline,
        };
    }
    match service.send().await {
        // It refuses the empty login, so it works.
        Ok(r) if r.status().as_u16() == 401 => Reach::Up,
        Ok(_) => Reach::Down,
        Err(_) => Reach::Offline,
    }
}

async fn attempt<T>(
    account: &Account,
    login: impl std::future::Future<Output = Result<T, SFError>>,
) -> Result<T, Problem> {
    let Ok(result) = tokio::time::timeout(Duration::from_secs(60), login).await else {
        return Err(Problem::Network);
    };
    match result {
        Ok(t) => Ok(t),
        Err(e) => {
            // Other errors can contain the whole answer with its token.
            if matches!(e, SFError::ServerError(_) | SFError::ConnectionError) {
                log::debug!("login: {e:?}");
            }
            let reach = match e {
                SFError::ConnectionError => reach(account).await,
                _ => Reach::Up,
            };
            Err(explain(account, &e, reach))
        }
    }
}

/// The list of characters comes after the login. The password was right then, so
/// an error can only be the server or the connection.
async fn listed<T>(
    list: impl std::future::Future<Output = Result<T, SFError>>,
) -> Result<T, Problem> {
    match tokio::time::timeout(Duration::from_secs(60), list).await {
        Ok(Ok(list)) => Ok(list),
        Ok(Err(_)) => Err(Problem::Trouble),
        Err(_) => Err(Problem::Network),
    }
}

/// One login that gives sessions to play with.
pub async fn sessions(account: &Account, password: &str) -> Result<Vec<Player>, Problem> {
    let list = match account.login() {
        Login::Sso { name } => {
            let sso = attempt(account, SFAccount::login(name.into(), password.into())).await?;
            listed(Player::all_of(sso)).await?
        }
        Login::Direct { name, server } => {
            vec![attempt(account, Player::login(name, password, server)).await?]
        }
    };
    if list.is_empty() {
        return Err(Problem::NoCharacters);
    }
    Ok(list)
}

/// Only checks the login and gives the names of the characters.
pub async fn check(account: &Account, password: &str) -> Result<Vec<String>, Problem> {
    let label = |name: &str, host: Option<&str>| format!("{name} ({})", host.unwrap_or("?"));
    let names: Vec<_> = match account.login() {
        // Does not enter the game, so nobody who plays gets logged out.
        Login::Sso { name } => {
            let sso = attempt(account, SFAccount::login(name.into(), password.into())).await?;
            let list = listed(sso.characters()).await?;
            list.iter()
                .flatten()
                .map(|s| label(s.username(), s.server_url().host_str()))
                .collect()
        }
        Login::Direct { .. } => sessions(account, password)
            .await?
            .iter()
            .map(|s| label(s.username(), s.server_url().host_str()))
            .collect(),
    };
    if names.is_empty() {
        return Err(Problem::NoCharacters);
    }
    Ok(names)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Ok,
    Error,
    /// Logged out by the user. Nothing logs in until they log in again.
    Out,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Status {
    pub state: State,
    /// What went wrong.
    #[serde(default)]
    pub text: String,
    pub at: DateTime<Local>,
}

/// The last result per account. An account without one was never checked.
pub fn all() -> BTreeMap<String, Status> {
    fs::read_to_string(FILE)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

pub fn is_out(account: &str) -> bool {
    all().get(account).is_some_and(|s| s.state == State::Out)
}

/// Characters that play at the same time share the file.
static WRITING: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// None forgets the account.
pub fn set(account: &str, state: Option<(State, String)>) -> std::io::Result<()> {
    let _writing = WRITING.lock();
    let mut all = all();
    match state {
        Some((state, text)) => {
            let at = Local::now();
            all.insert(account.into(), Status { state, text, at });
        }
        None => {
            all.remove(account);
        }
    }
    fs::create_dir_all("logs")?;
    let tmp = format!("{FILE}.{}.tmp", std::process::id());
    fs::write(&tmp, serde_json::to_string_pretty(&all)?)?;
    fs::rename(tmp, FILE)
}

fn state_after(problem: Option<&Problem>) -> (State, String) {
    match problem {
        None => (State::Ok, String::new()),
        Some(Problem::LoggedOut) => (State::Out, String::new()),
        Some(p) => (State::Error, p.to_string()),
    }
}

/// Notes how a login or a run went. A logout by the user stays.
pub fn note(account: &str, problem: Option<&Problem>) {
    if is_out(account) {
        return;
    }
    if let Err(e) = set(account, Some(state_after(problem))) {
        eprintln!("could not write {FILE}: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_failed_login_gets_its_own_message() {
        let sf = Account::sf("me");
        let local = Account {
            name: "me".into(),
            typ: AccountType::Local,
            server: "s1.sfgame.eu".into(),
        };
        let gone = || SFError::ConnectionError;
        assert_eq!(explain(&sf, &gone(), Reach::Up), Problem::Credentials);
        assert_eq!(explain(&sf, &gone(), Reach::Down), Problem::Trouble);
        assert_eq!(explain(&sf, &gone(), Reach::Offline), Problem::Network);
        assert_eq!(explain(&local, &gone(), Reach::Offline), Problem::Network);
        assert_eq!(explain(&local, &gone(), Reach::Up), Problem::Trouble);
        assert_eq!(
            explain(&local, &gone(), Reach::Down),
            Problem::Server("s1.sfgame.eu".into())
        );
        for text in ["wrong pass", "Wrong Password", "player not found"] {
            let e = SFError::ServerError(text.into());
            assert_eq!(explain(&local, &e, Reach::Up), Problem::Credentials);
        }
        let e = SFError::ServerError("server full".into());
        assert_eq!(
            explain(&local, &e, Reach::Up).to_string(),
            "the login failed: server full"
        );
        // Tokens of the answer must not reach the log.
        let e = SFError::ParsingError("access_token abc".into());
        assert!(!explain(&sf, &e, Reach::Up).to_string().contains("abc"));
    }

    /// The bot stops for good after a few wrong passwords, so trouble after the
    /// login must not look like one.
    #[tokio::test(start_paused = true)]
    async fn trouble_after_the_login_is_no_wrong_password() {
        let broken = listed(async { Err::<(), _>(SFError::ConnectionError) });
        assert_eq!(broken.await, Err(Problem::Trouble));
        let silent = listed(std::future::pending::<Result<(), SFError>>());
        assert_eq!(silent.await, Err(Problem::Network));
    }

    /// The page shows exactly these words as its status.
    #[test]
    fn the_page_gets_the_state_of_each_account() {
        let json = |problem: Option<&Problem>| {
            let (state, text) = state_after(problem);
            let at = Local::now();
            let v = serde_json::to_value(Status { state, text, at }).unwrap();
            (v["state"].clone(), v["text"].clone())
        };
        assert_eq!(json(None), ("ok".into(), "".into()));
        assert_eq!(json(Some(&Problem::LoggedOut)), ("out".into(), "".into()));
        let wrong = json(Some(&Problem::Credentials));
        assert_eq!(wrong, ("error".into(), "wrong username or password".into()));
    }
}
