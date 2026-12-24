//! A character on its server. Like the `SimpleSession` of sf-api, but it also
//! reads answers that the library does not know yet.
use crate::bot::{
    legendary,
    wheel::{self, Wheel},
};
use chrono::Local;
use sf_api::{
    command::Command,
    error::SFError,
    gamestate::GameState,
    response::Response,
    session::{ServerConnection, Session},
    sso::SFAccount,
};
use std::{collections::BTreeMap, time::Duration};

pub struct Player {
    session: Session,
    /// Boxed, because it is large and every future that holds a player copies it.
    state: Option<Box<GameState>>,
    wheels: Vec<Wheel>,
    /// The last answer about the gems in the Legendary Dungeon.
    gems: String,
    /// The last answers about the Legendary Dungeon as the server sent them.
    dungeon: BTreeMap<String, String>,
    /// The last answer did not arrive.
    offline: bool,
}

async fn short_sleep() {
    tokio::time::sleep(Duration::from_millis(1500)).await;
}

impl Player {
    fn new(session: Session, state: Option<Box<GameState>>) -> Self {
        Self {
            session,
            state,
            wheels: Vec::new(),
            gems: String::new(),
            dungeon: BTreeMap::new(),
            offline: false,
        }
    }

    pub async fn login(name: &str, password: &str, server: &str) -> Result<Self, SFError> {
        let server = ServerConnection::new(server).ok_or(SFError::ConnectionError)?;
        let mut session = Session::new(name, password, server);
        let answer = session.login().await?;
        let mut player = Self::new(session, None);
        player.note_dungeon(&answer);
        player.state = Some(Box::new(GameState::new(answer)?));
        short_sleep().await;
        Ok(player)
    }

    /// All characters of an S&F account. They log in with their first command.
    pub async fn login_sf_account(name: &str, password: &str) -> Result<Vec<Self>, SFError> {
        let account = SFAccount::login(name.to_string(), password.to_string()).await?;
        let found = account.characters().await?;
        Ok(found
            .into_iter()
            .flatten()
            .map(|s| Self::new(s, None))
            .collect())
    }

    pub fn server_url(&self) -> &url::Url {
        self.session.server_url()
    }
    /// Names the files of this character.
    pub fn id(&self) -> String {
        crate::id(
            self.server_url().host_str().unwrap_or("server"),
            self.username(),
        )
    }
    pub fn username(&self) -> &str {
        self.session.username()
    }
    pub fn game_state(&self) -> Option<&GameState> {
        self.state.as_deref()
    }
    pub fn wheels(&self) -> &[Wheel] {
        &self.wheels
    }

    pub fn gem_offers(&self) -> Vec<u32> {
        legendary::gem_offers(&self.gems)
    }

    pub fn ambush(&self) -> Option<u16> {
        legendary::ambush(self.dungeon.get("iadungeon")?)
    }

    /// Most of it only comes with the login and after a step in the dungeon, not
    /// with every update.
    fn note_dungeon(&mut self, answer: &Response) {
        for (key, value) in answer.values() {
            if key.starts_with("iadungeon") || matches!(*key, "iapendingitems" | "iamerchant") {
                let value = value.as_str().to_string();
                self.dungeon.insert((*key).to_string(), value);
            }
        }
        let gems = answer.values().get("iadungeonsoulstones");
        let gems = gems.map(|v| v.as_str().to_string());
        if let Some(text) = gems.filter(|text| *text != self.gems) {
            // sf-api 0.5.0 has names for 1 to 23.
            let odd = |n: &u32| !(1..=23).contains(n);
            if legendary::gem_offers(&text).iter().any(odd) {
                crate::bot::runner::log(&format!("  unknown gems {text}"));
            }
            self.gems = text;
        }
    }

    /// For reports about rooms and doors that the library has no name for.
    pub fn raw_dungeon(&self) -> String {
        let lines = self.dungeon.iter().map(|(k, v)| format!("{k}={v}"));
        lines.collect::<Vec<_>>().join(" ")
    }

    pub fn forget_players(&mut self) {
        if let Some(gs) = &mut self.state {
            gs.lookup.reset_lookups();
            gs.hall_of_fames.players.clear();
        }
    }

    /// After an error the state is gone and the next command logs in again. Only a
    /// lost connection gets one more try with the same session. If somebody else
    /// logged in, the server says so then, and nobody is thrown out.
    pub async fn send_command(&mut self, cmd: &Command) -> Result<&GameState, SFError> {
        let mut state = match self.state.take() {
            Some(state) => state,
            None => {
                let answer = self.session.login().await?;
                self.note_dungeon(&answer);
                let state = Box::new(GameState::new(answer)?);
                short_sleep().await;
                state
            }
        };
        let answer = match self.session.send_command(cmd).await {
            Ok(answer) => answer,
            Err(SFError::ConnectionError) if !self.offline => {
                self.offline = true;
                self.state = Some(state);
                return Err(SFError::ConnectionError);
            }
            Err(e) => {
                self.offline = false;
                // The server only refused to show a player, the session is fine.
                let text = e.to_string().to_lowercase();
                if crate::bot::runner::is_busy(&text) || text.contains("player not found") {
                    self.state = Some(state);
                }
                return Err(e);
            }
        };
        self.offline = false;
        let raw = |key| answer.values().get(key).map(|v| v.as_str().to_string());
        let (wheels, won) = (raw("wheelsactive"), raw("wheelresult"));
        self.note_dungeon(&answer);
        if let Err(e) = state.update(answer) {
            // The new wheel answers with numbers of a new meaning.
            if won.is_none() {
                return Err(e);
            }
        }
        if let Some(text) = wheels {
            let offset = state.server_time().current() - Local::now().naive_local();
            self.wheels = wheel::parse(&text, offset.num_seconds());
            crate::bot::runner::log(&format!("  wheels {text}"));
        }
        if let Some(text) = won {
            crate::bot::runner::log(&format!("  wheel result {text}"));
        }
        Ok(self.state.insert(state))
    }
}
