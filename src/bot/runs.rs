//! Every life in the Legendary Dungeon is written down: doors, fights, life
//! left. From that the GUI shows what paid off, and the bot can learn from it.
use chrono::{DateTime, Local, NaiveDateTime, TimeZone};
use serde::{Deserialize, Serialize};
use sf_api::{
    command::Command,
    gamestate::{legendary_dungeon::*, GameState},
};
use std::{collections::BTreeMap, fs, path::PathBuf};

const FOLDER: &str = "logs/dungeon";
/// Fewer cases than this are luck, not knowledge.
const MIN_DOORS: usize = 8;
const MIN_FIGHTS: usize = 20;
const MIN_ESCAPES: usize = 10;

/// What the recorder needs to know about a state.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct View {
    pub event: Option<DateTime<Local>>,
    pub attempt: u32,
    pub floor: u32,
    /// Life in percent.
    pub hp: f64,
    pub keys: u32,
    pub blessings: Vec<String>,
    pub curses: Vec<String>,
    pub doors: Option<[Door; 2]>,
    /// The monster, chest or room in front of us.
    pub place: String,
    pub dead: bool,
}

fn names(list: &[Option<DungeonEffect>]) -> Vec<String> {
    let active = list.iter().flatten().filter(|e| e.remaining_uses > 0);
    active.map(|e| format!("{:?}", e.typ)).collect()
}

/// None if no run is active.
pub fn view(gs: &GameState) -> Option<View> {
    use LegendaryDungeonStatus as S;
    let status = gs.legendary_dungeon.status();
    let d = match status {
        S::DoorSelect { dungeon, .. }
        | S::Room { dungeon, .. }
        | S::PickGem { dungeon, .. }
        | S::TakeItem { dungeon, .. }
        | S::Healing { dungeon, .. } => dungeon,
        S::Unavailable | S::NotEntered(_) | S::Ended(_) | S::Unknown => return None,
    };
    Some(View {
        event: gs.legendary_dungeon.start,
        attempt: d.stats.attempts,
        floor: d.current_floor,
        hp: d.current_hp as f64 * 100.0 / d.max_hp.max(1) as f64,
        keys: d.keys,
        blessings: names(&d.blessings),
        curses: names(&d.curses),
        doors: match status {
            S::DoorSelect { doors, .. } => Some(doors.clone()),
            _ => None,
        },
        place: match status {
            S::Room { encounter, typ, .. } => match encounter {
                RoomEncounter::Monster(_) => "Monster".into(),
                RoomEncounter::Unknown => format!("{typ:?}"),
                _ if matches!(typ, RoomType::Generic | RoomType::Encounter) => {
                    format!("{encounter:?}")
                }
                _ => format!("{typ:?}"),
            },
            _ => String::new(),
        },
        dead: matches!(status, S::Healing { .. }),
    })
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum What {
    Enter,
    Door {
        typ: String,
        trap: Option<String>,
        /// The one that was not taken.
        other: String,
    },
    Fight,
    Flee,
    Use(String),
    Leave(String),
    Buy(String),
    Gem(String),
    /// Only a step on the way.
    Go,
}

fn what(cmd: &Command, before: Option<&View>) -> What {
    use Command as C;
    let place = || before.map(|b| b.place.clone()).unwrap_or_default();
    match cmd {
        C::LegendaryDungeonEnter { .. } => What::Enter,
        C::LegendaryDungeonPickDoor { pos, typ } => {
            let doors = before.and_then(|b| b.doors.as_ref());
            let trap = doors.and_then(|d| d.get(*pos)?.trap);
            let other = doors.and_then(|d| d.get(1 - (*pos).min(1)));
            What::Door {
                typ: format!("{typ:?}"),
                trap: trap.map(|t| format!("{t:?}")),
                other: other.map(|d| format!("{:?}", d.typ)).unwrap_or_default(),
            }
        }
        C::LegendaryDungeonMonsterFight => What::Fight,
        C::LegendaryDungeonMonsterEscape | C::LegendaryDungeonEncounterEscape => What::Flee,
        C::LegendaryDungeonEncounterInteract | C::LegendaryDungeonRoomInteract => {
            What::Use(place())
        }
        C::LegendaryDungeonEncounterLeave | C::LegendaryDungeonRoomLeave => What::Leave(place()),
        C::LegendaryDungeonBuyBlessing { effect, .. } => What::Buy(format!("{effect:?}")),
        C::LegendaryDungeonPickGem { gem_type } => What::Gem(format!("{gem_type:?}")),
        _ => What::Go,
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct Step {
    pub at: DateTime<Local>,
    pub floor: u32,
    pub what: What,
    /// Life in percent before and after.
    pub hp: f64,
    pub left: f64,
    pub keys: u32,
    /// What was active before the step.
    #[serde(default)]
    pub blessings: Vec<String>,
    #[serde(default)]
    pub curses: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum End {
    Died,
    /// The last floor is done, or the event closed the run.
    Over,
}

/// From full life to death.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct Life {
    pub event: Option<DateTime<Local>>,
    pub attempt: u32,
    /// The floor on which it began, 0 is in front of the first one.
    pub from: u32,
    pub floor: u32,
    /// The bot did not see all of it.
    pub partial: bool,
    pub end: Option<End>,
    pub steps: Vec<Step>,
}
impl Life {
    pub fn floors(&self) -> u32 {
        self.floor.saturating_sub(self.from)
    }
    /// The fight, door or room that ended it.
    fn cause(&self) -> Option<&Step> {
        let died = self.end == Some(End::Died);
        self.steps.last().filter(|_| died)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct Book {
    pub lives: Vec<Life>,
}

impl Book {
    /// One command and what it did. `after` is None when the run is over.
    pub fn add(
        &mut self,
        cmd: &Command,
        before: Option<&View>,
        after: Option<&View>,
        now: DateTime<Local>,
    ) {
        self.note(what(cmd, before), before, after, now);
    }

    fn note(
        &mut self,
        what: What,
        before: Option<&View>,
        after: Option<&View>,
        now: DateTime<Local>,
    ) {
        let Some(seen) = before.filter(|_| what != What::Enter).or(after) else {
            return;
        };
        let begins = what == What::Enter;
        let same = |life: &Life| {
            let event = life.event.is_none() || seen.event.is_none() || life.event == seen.event;
            life.end.is_none() && event && life.attempt == seen.attempt && life.floor <= seen.floor
        };
        if begins || !self.lives.last().is_some_and(same) {
            self.lives.push(Life {
                event: seen.event,
                attempt: seen.attempt,
                from: seen.floor,
                floor: seen.floor,
                // In front of the first door nothing was missed.
                partial: !begins && (seen.floor > 0 || seen.attempt > 1),
                end: None,
                steps: Vec::new(),
            });
        }
        let Some(life) = self.lives.last_mut() else {
            return;
        };
        // Someone played on by hand in between.
        life.partial |= seen.floor > life.floor;
        life.floor = life.floor.max(seen.floor);
        let dead = after.is_some_and(|a| a.dead);
        let left = match after {
            Some(_) if dead => 0.0,
            Some(a) => a.hp,
            None => seen.hp,
        };
        if let Some(a) = after.filter(|a| !a.dead) {
            life.floor = life.floor.max(a.floor);
        }
        let nothing = what == What::Go && (left - seen.hp).abs() < 0.05;
        if !nothing || dead {
            life.steps.push(Step {
                at: now,
                floor: life.floor,
                what,
                hp: seen.hp,
                left,
                keys: after.unwrap_or(seen).keys,
                blessings: seen.blessings.clone(),
                curses: seen.curses.clone(),
            });
        }
        life.end = if dead {
            Some(End::Died)
        } else if after.is_none() {
            Some(End::Over)
        } else {
            None
        };
    }

    fn path(id: &str) -> PathBuf {
        PathBuf::from(FOLDER).join(format!("{id}.json"))
    }

    /// Without a file, what the log still knows.
    pub fn load(id: &str) -> Self {
        let Ok(raw) = fs::read_to_string(Self::path(id)) else {
            let log: String = ["logs/bot.old.log", "logs/bot.log"]
                .iter()
                .filter_map(|f| fs::read_to_string(f).ok())
                .collect();
            return Self::from_log(&log, id);
        };
        serde_json::from_str(&raw).unwrap_or_else(|_| {
            // Kept aside, the next step would overwrite it.
            let _ = fs::rename(Self::path(id), Self::path(id).with_extension("broken"));
            Self::default()
        })
    }
    pub fn save(&self, id: &str) -> std::io::Result<()> {
        fs::create_dir_all(FOLDER)?;
        let tmp = Self::path(id).with_extension("tmp");
        fs::write(&tmp, serde_json::to_string(self)?)?;
        fs::rename(tmp, Self::path(id))
    }

    /// Runs from before there were statistics.
    fn from_log(log: &str, id: &str) -> Self {
        let mut book = Self::default();
        let (host, name) = id.split_once('_').unwrap_or_default();
        // Old lines do not name the character, only the line at the start does.
        let (start, visit) = (format!("Start: {name} @ {host} "), format!("Visit: {id}"));
        let mut mine = false;
        let mut last: Option<View> = None;
        let mut step: Option<What> = None;
        for line in log.lines() {
            let Some((time, text)) = line.split_at_checked(20) else {
                continue;
            };
            let (who, text) = match text.strip_prefix('<').and_then(|t| t.split_once("> ")) {
                Some((who, text)) => (who == id, text),
                None => {
                    if text.starts_with("Start: ") || text.starts_with("Visit: ") {
                        mine = text.starts_with(&start) || text == visit;
                    }
                    (mine, text)
                }
            };
            if !who {
                continue;
            }
            if let Some((_, reason)) = text.split_once("] Legendary: ") {
                step = Some(from_reason(reason));
            } else if let Some(after) = View::from_line(text, last.as_ref()) {
                let Some(what) = step.take() else { continue };
                let at = NaiveDateTime::parse_from_str(time.trim(), "%F %T").ok();
                let at = at.and_then(|t| Local.from_local_datetime(&t).earliest());
                let Some(at) = at else { continue };
                // The first line only shows the state after the step.
                let door = u32::from(matches!(what, What::Door { .. }));
                let guess = View {
                    floor: after.floor.saturating_sub(door),
                    ..after.clone()
                };
                let before = last.as_ref().unwrap_or(&guess);
                book.note(what, Some(before), Some(&after), at);
                last = Some(after);
            }
        }
        book
    }
}

/// The reasons in the log are written in legendary.rs.
fn from_reason(reason: &str) -> What {
    let first = reason.split_whitespace().next().unwrap_or_default();
    if let Some((left, right)) = reason
        .strip_prefix("Left ")
        .and_then(|r| r.split_once(", right "))
    {
        let part = |t: &str| {
            let (typ, rest) = t.split_once(" trap ").unwrap_or((t, ""));
            let (trap, score) = rest.split_once(" score ").unwrap_or((rest, "None"));
            let inner = |t: &str| {
                let t = t.strip_prefix("Some(")?.strip_suffix(')')?;
                Some(t.to_string())
            };
            let score = inner(score).and_then(|s| s.parse::<i32>().ok());
            (typ.to_string(), inner(trap), score)
        };
        let (l, r) = (part(left), part(right));
        let (took, other) = if r.2 > l.2 { (r, l) } else { (l, r) };
        return What::Door {
            typ: took.0,
            trap: took.1,
            other: other.0,
        };
    }
    if first == "Boss" || first == "Monster" {
        return if reason.contains(", only ") {
            What::Flee
        } else {
            What::Fight
        };
    }
    if reason.ends_with(" is loot") {
        return What::Use(first.into());
    }
    if reason.ends_with(" is risky") {
        return What::Leave(first.into());
    }
    if reason.ends_with(" keys") && reason.contains(" for ") {
        return What::Buy(first.into());
    }
    if reason.starts_with("Event is open") || reason.starts_with("Healed, go on") {
        return What::Enter;
    }
    What::Go
}

impl View {
    /// Reads the line "dungeon floor 3/100 hp 86.9% keys 1 blessings [..] curses [..] items ..".
    fn from_line(text: &str, last: Option<&View>) -> Option<Self> {
        let text = text.trim_start().strip_prefix("dungeon floor ")?;
        let (floor, text) = text.split_once('/')?;
        let (_, text) = text.split_once(" hp ")?;
        let (hp, text) = text.split_once("% keys ")?;
        let (keys, text) = text.split_once(" blessings [")?;
        let (blessings, text) = text.split_once("] curses [")?;
        let (curses, _) = text.split_once(']')?;
        let list = |t: &str| -> Vec<String> {
            let names = t.split(", ").filter_map(|e| e.split_once(" x"));
            names
                .filter(|(_, n)| *n != "0")
                .map(|(e, _)| e.into())
                .collect()
        };
        let hp = hp.parse().ok()?;
        // The log does not count the lives, but after a death there is a new one.
        let attempt = last.map_or(1, |l| l.attempt + u32::from(l.dead && hp > 0.0));
        Some(Self {
            attempt,
            floor: floor.parse().ok()?,
            hp,
            keys: keys.parse().ok()?,
            blessings: list(blessings),
            curses: list(curses),
            dead: hp <= 0.0,
            ..Self::default()
        })
    }
}

/// What happened on one floor, from its door to the next one.
struct Floor<'a> {
    who: &'a str,
    floor: u32,
    door: &'a str,
    trap: bool,
    effects: Vec<&'a str>,
    loss: f64,
    died: bool,
}

fn floors(books: &[(String, Book)]) -> Vec<Floor<'_>> {
    let mut all = Vec::new();
    for (who, book) in books {
        for life in &book.lives {
            let starts: Vec<usize> = (0..life.steps.len())
                .filter(|i| matches!(life.steps[*i].what, What::Door { .. }))
                .collect();
            for (n, i) in starts.iter().enumerate() {
                let end = starts.get(n + 1).copied().unwrap_or(life.steps.len());
                // The last floor counts only once it is over.
                if end == life.steps.len() && life.end.is_none() {
                    continue;
                }
                let (first, last) = (&life.steps[*i], &life.steps[end - 1]);
                let What::Door { typ, trap, .. } = &first.what else {
                    continue;
                };
                all.push(Floor {
                    who,
                    floor: first.floor,
                    door: typ,
                    trap: trap.is_some(),
                    effects: (first.blessings.iter().chain(&first.curses))
                        .map(String::as_str)
                        .collect(),
                    loss: first.hp - last.left,
                    died: end == life.steps.len() && life.end == Some(End::Died),
                });
            }
        }
    }
    all
}

/// How a choice did, compared with the same ten floors of the same character.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Score {
    pub name: String,
    pub count: usize,
    pub deaths: usize,
    /// Life lost per floor, in percentage points. Below zero means healed.
    pub loss: f64,
    /// More than usual on these floors.
    pub extra: f64,
    /// What the strategy adds to the score of the door. Zero while unsure.
    pub bonus: i32,
}

fn scores<'a>(floors: &'a [Floor<'a>], kinds: impl Fn(&Floor<'a>) -> Vec<String>) -> Vec<Score> {
    let mut usual: BTreeMap<(&str, u32), (f64, f64)> = BTreeMap::new();
    for f in floors {
        let (sum, n) = usual.entry((f.who, f.floor / 10)).or_default();
        *sum += f.loss;
        *n += 1.0;
    }
    let mut all: BTreeMap<String, Score> = BTreeMap::new();
    for f in floors {
        let (sum, n) = usual[&(f.who, f.floor / 10)];
        for name in kinds(f) {
            let s = all.entry(name.clone()).or_insert_with(|| Score {
                name,
                ..Score::default()
            });
            s.count += 1;
            s.deaths += usize::from(f.died);
            s.loss += f.loss;
            s.extra += f.loss - sum / n;
        }
    }
    let mut all: Vec<_> = all.into_values().collect();
    for s in &mut all {
        let n = s.count as f64;
        s.loss /= n;
        s.extra /= n;
        if s.count >= MIN_DOORS {
            // Few cases move the score only a little.
            let sure = n / (n + 10.0);
            s.bonus = (-2.0 * s.extra * sure).clamp(-30.0, 30.0).round() as i32;
        }
    }
    all.sort_by_key(|s| std::cmp::Reverse(s.count));
    all
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Fights {
    /// Life before the fight, in percent.
    pub from: u32,
    pub to: u32,
    pub count: usize,
    pub loss: f64,
    pub deaths: usize,
}

/// (life before, loss, died) of all fights or escapes.
fn duels<'a>(books: impl Iterator<Item = &'a Book>, kind: &What) -> Vec<(f64, f64, bool)> {
    let mut all = Vec::new();
    for life in books.flat_map(|b| &b.lives) {
        for (i, s) in life.steps.iter().enumerate() {
            // With this blessing a fight says nothing about the monster.
            let easy = s.blessings.iter().any(|b| b == "OneHitWonder");
            if s.what == *kind && !easy {
                let died = life.end == Some(End::Died) && i + 1 == life.steps.len();
                all.push((s.hp, s.hp - s.left, died));
            }
        }
    }
    all
}

/// What the strategy "by statistics" uses.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Learned {
    pub lives: usize,
    pub floors: usize,
    /// Added to the score of a door. Only kinds with enough cases.
    pub doors: BTreeMap<String, i32>,
    /// Below this life in percent the bot runs. None: not enough fights.
    pub flee: Option<u8>,
    pub fights: usize,
    pub escapes: usize,
}

pub fn learn(books: &[(String, Book)], me: &str) -> Learned {
    let list = floors(books);
    let own = || {
        let mine = books.iter().filter(|(id, _)| id == me);
        mine.map(|(_, b)| b)
    };
    // Own fights say more, the others help as long as there are too few.
    let mut fights = duels(own(), &What::Fight);
    let mut escapes = duels(own(), &What::Flee);
    if fights.len() < MIN_FIGHTS {
        let all = || books.iter().map(|(_, b)| b);
        fights = duels(all(), &What::Fight);
        escapes = duels(all(), &What::Flee);
    }
    let mean = |l: &[(f64, f64, bool)]| l.iter().map(|x| x.1).sum::<f64>() / l.len().max(1) as f64;
    let flee = (fights.len() >= MIN_FIGHTS).then(|| {
        let mut losses: Vec<f64> = fights.iter().map(|f| f.1).collect();
        losses.sort_by(f64::total_cmp);
        // Nine out of ten fights cost less than this.
        let bad = losses[(losses.len() * 9 / 10).min(losses.len() - 1)];
        if escapes.len() >= MIN_ESCAPES && mean(&escapes) >= mean(&fights) {
            return 10;
        }
        (bad + 5.0).clamp(10.0, 80.0) as u8
    });
    Learned {
        lives: books.iter().map(|(_, b)| b.lives.len()).sum(),
        floors: list.len(),
        doors: scores(&list, |f| vec![f.door.into()])
            .into_iter()
            .filter(|s| s.count >= MIN_DOORS)
            .map(|s| (s.name, s.bonus))
            .collect(),
        flee,
        fights: fights.len(),
        escapes: escapes.len(),
    }
}

/// The books of all characters on this computer.
pub fn library(ids: impl IntoIterator<Item = String>) -> Vec<(String, Book)> {
    ids.into_iter()
        .map(|id| (id.clone(), Book::load(&id)))
        .filter(|(_, b)| !b.lives.is_empty())
        .collect()
}
/// The characters with a saved state or a book.
pub fn known() -> Vec<String> {
    let mut ids: Vec<String> = ["state", FOLDER]
        .iter()
        .filter_map(|d| fs::read_dir(d).ok())
        .flatten()
        .flatten()
        .filter_map(|f| {
            let name = f.file_name();
            Some(name.to_str()?.strip_suffix(".json")?.to_string())
        })
        .collect();
    ids.sort();
    ids.dedup();
    ids
}

/// All tables of the page.
pub fn report(books: &[(String, Book)], me: &str) -> serde_json::Value {
    let own: Vec<(String, Book)> = books.iter().filter(|(id, _)| id == me).cloned().collect();
    let lives: Vec<&Life> = own.iter().flat_map(|(_, b)| &b.lives).collect();
    // A life that still goes on, or of which something is missing, has no length yet.
    let whole: Vec<&&Life> = (lives.iter())
        .filter(|l| l.end.is_some() && !l.partial)
        .collect();
    let average = (!whole.is_empty())
        .then(|| whole.iter().map(|l| f64::from(l.floors())).sum::<f64>() / whole.len() as f64);
    let rows: Vec<_> = (lives.iter().rev().take(50))
        .map(|l| {
            let count = |w: &What| l.steps.iter().filter(|s| s.what == *w).count();
            // Life left at the door to the next floor.
            let mut path: Vec<(u32, f64)> = Vec::new();
            for s in &l.steps {
                match path.last_mut() {
                    Some(p) if p.0 == s.floor => p.1 = s.left,
                    _ => path.push((s.floor, s.left)),
                }
            }
            serde_json::json!({
                "started": l.steps.first().map(|s| s.at), "last": l.steps.last().map(|s| s.at),
                "attempt": l.attempt, "from": l.from, "floor": l.floor, "floors": l.floors(),
                "partial": l.partial, "end": l.end, "fights": count(&What::Fight),
                "escapes": count(&What::Flee), "path": path,
                "cause": l.cause().map(|s| &s.what),
            })
        })
        .collect();
    let list = floors(books);
    let fights = duels(books.iter().map(|(_, b)| b), &What::Fight);
    let escapes = duels(books.iter().map(|(_, b)| b), &What::Flee);
    let table = |duels: &[(f64, f64, bool)]| -> Vec<Fights> {
        [(0, 25), (25, 50), (50, 75), (75, 101)]
            .map(|(from, to)| {
                let within =
                    |d: &&(f64, f64, bool)| (f64::from(from)..f64::from(to)).contains(&d.0);
                let here: Vec<_> = duels.iter().filter(within).collect();
                Fights {
                    from,
                    to: to.min(100),
                    count: here.len(),
                    loss: here.iter().map(|d| d.1).sum::<f64>() / here.len().max(1) as f64,
                    deaths: here.iter().filter(|d| d.2).count(),
                }
            })
            .into_iter()
            .filter(|f| f.count > 0)
            .collect()
    };
    let traps = |f: &Floor| vec![if f.trap { "trap" } else { "no trap" }.to_string()];
    serde_json::json!({
        "lives": rows, "whole": whole.len(), "average": average,
        "best": lives.iter().map(|l| l.floors()).max(),
        "highest": lives.iter().map(|l| l.floor).max(),
        "characters": books.len(),
        "doors": scores(&list, |f| vec![f.door.into()]),
        "traps": scores(&list, traps),
        "effects": scores(&list, |f| f.effects.iter().map(|e| e.to_string()).collect()),
        "fights": table(&fights), "escapes": table(&escapes),
        "learned": learn(books, me),
        "need": {"doors": MIN_DOORS, "fights": MIN_FIGHTS},
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(floor: u32, hp: f64) -> View {
        View {
            attempt: 1,
            floor,
            hp,
            ..View::default()
        }
    }
    fn dead(floor: u32) -> View {
        View {
            dead: true,
            ..at(floor, 0.0)
        }
    }
    fn door(typ: &str) -> What {
        What::Door {
            typ: typ.into(),
            trap: None,
            other: "Blocked".into(),
        }
    }
    /// One floor: through the door, then a fight that costs `loss`.
    fn floor(book: &mut Book, n: u32, typ: &str, hp: f64, loss: f64) -> f64 {
        let (now, left) = (Local::now(), hp - loss);
        book.note(door(typ), Some(&at(n - 1, hp)), Some(&at(n, hp)), now);
        let after = if left > 0.0 { at(n, left) } else { dead(n) };
        book.note(What::Fight, Some(&at(n, hp)), Some(&after), now);
        left
    }

    #[test]
    fn a_life_ends_with_death_and_the_next_one_is_new() {
        let (mut book, now) = (Book::default(), Local::now());
        book.note(What::Enter, None, Some(&at(0, 100.0)), now);
        let hp = floor(&mut book, 1, "Monster1", 100.0, 60.0);
        // Steps that change nothing are not worth a line.
        book.note(What::Go, Some(&at(1, hp)), Some(&at(1, hp)), now);
        floor(&mut book, 2, "Monster2", hp, 40.0);
        let second = View {
            attempt: 2,
            ..at(2, 100.0)
        };
        book.note(What::Enter, Some(&dead(2)), Some(&second), now);
        assert_eq!(book.lives.len(), 2);
        let first = &book.lives[0];
        assert_eq!((first.floors(), first.end), (2, Some(End::Died)));
        assert_eq!(first.cause().map(|s| &s.what), Some(&What::Fight));
        assert!(!first.partial && first.steps.len() == 5);
        assert_eq!((book.lives[1].from, book.lives[1].end), (2, None));
        // The run is finished.
        book.note(What::Go, Some(&second), None, now);
        assert_eq!(book.lives[1].end, Some(End::Over));
        let raw = serde_json::to_string(&book).unwrap();
        assert_eq!(serde_json::from_str::<Book>(&raw).unwrap(), book);
    }

    #[test]
    fn what_the_bot_did_not_see_does_not_count() {
        let mut book = Book::default();
        // It comes in on floor 7, later someone plays three floors by hand.
        floor(&mut book, 8, "Monster1", 90.0, 10.0);
        assert!(book.lives[0].partial);
        floor(&mut book, 12, "Monster1", 70.0, 70.0);
        assert_eq!((book.lives.len(), book.lives[0].floor), (1, 12));
        let books = [("me".to_string(), book)];
        let r = report(&books, "me");
        assert_eq!((&r["whole"], &r["average"]), (&0.into(), &().into()));
        assert_eq!(r["highest"], 12);
        assert!(report(&books, "you")["best"].is_null());
    }

    #[test]
    fn learns_only_from_enough_cases() {
        let mut book = Book::default();
        let now = Local::now();
        let mut play = |lives: u32| {
            for life in 1..=lives {
                let enter = View {
                    attempt: 1,
                    ..at(0, 100.0)
                };
                book.note(What::Enter, None, Some(&enter), now);
                // One kind costs twice as much as the other.
                let hp = floor(&mut book, 1, "Monster1", 100.0, 10.0);
                let hp = floor(&mut book, 2, "Monster3", hp, 30.0);
                floor(
                    &mut book,
                    3,
                    "Monster1",
                    hp,
                    if life % 2 == 0 { 60.0 } else { 10.0 },
                );
            }
            learn(&[("me".to_string(), book.clone())], "me")
        };
        let few = play(3);
        assert_eq!((few.flee, few.fights), (None, 9));
        assert!(few.doors.is_empty(), "{few:?}");
        let many = play(12);
        assert_eq!(many.lives, 15);
        assert!(many.doors["Monster1"] > many.doors["Monster3"], "{many:?}");
        assert!(many.doors.values().all(|b| b.abs() <= 30));
        // More than one fight in ten took 60%.
        assert_eq!(many.flee, Some(65));
    }

    /// The run that was played before there were statistics.
    #[test]
    fn reads_old_runs_from_the_log() {
        let log = "\
2026-12-19 17:29:53 Start: Hero @ s1.example | class Assassin | level 261
2026-12-19 17:29:59 [1] Legendary: Left Monster1 trap None score Some(35), right MysteryDoor trap Some(SwingingAxe) score Some(40)
2026-12-19 17:29:59   level 261 xp 1
2026-12-19 17:29:59   dungeon floor 1/100 hp 100.0% keys 0 blessings [] curses [] items 0 silver 0
2026-12-19 17:30:07 [2] Legendary: Monster 5203, 100% HP is enough
2026-12-19 17:30:07   dungeon floor 1/100 hp 86.9% keys 1 blessings [] curses [] items 0 silver 0
2026-12-19 17:31:00 Start: Other @ s1.example | class Mage | level 9
2026-12-19 17:31:05 [1] Legendary: Boss 3
2026-12-19 17:31:05   dungeon floor 40/100 hp 5.0% keys 0 blessings [] curses [] items 0 silver 0
2026-12-19 17:32:40 <s1.example_Hero> [12] Legendary: Left Blocked trap None score None, right KeyMasterShop trap None score Some(60)
2026-12-19 17:32:40 <s1.example_Hero>   dungeon floor 2/100 hp 86.9% keys 1 blessings [] curses [] items 0 gold 0
2026-12-19 17:32:47 <s1.example_Hero> [13] Legendary: OneHitWonder for 0 of 1 keys
2026-12-19 17:32:47 <s1.example_Hero>   dungeon floor 2/100 hp 86.9% keys 1 blessings [OneHitWonder x4] curses [] items 0 silver 0
";
        let book = Book::from_log(log, "s1.example_Hero");
        assert_eq!(book.lives.len(), 1, "{book:?}");
        let life = &book.lives[0];
        assert_eq!((life.floor, life.partial, life.end), (2, false, None));
        let kinds: Vec<_> = life.steps.iter().map(|s| s.what.clone()).collect();
        assert_eq!(
            kinds,
            [
                What::Door {
                    typ: "MysteryDoor".into(),
                    trap: Some("SwingingAxe".into()),
                    other: "Monster1".into()
                },
                What::Fight,
                door("KeyMasterShop"),
                What::Buy("OneHitWonder".into()),
            ]
        );
        assert!((life.steps[1].hp - life.steps[1].left - 13.1).abs() < 0.01);
        assert_eq!(Book::from_log(log, "s1.example_Other").lives[0].floor, 40);
        assert!(Book::from_log(log, "s1.example_Nobody").lives.is_empty());
    }

    /// The real run again, this time through the recorder.
    #[test]
    fn records_the_real_run() {
        let states: Vec<serde_json::Value> =
            serde_json::from_str(include_str!("../../testdata/legendary.json")).unwrap();
        let views: Vec<View> = states
            .into_iter()
            .map(|s| {
                let mut gs = crate::bot::tests::state();
                gs.legendary_dungeon = serde_json::from_value(serde_json::json!({
                    "theme": "LordOfTheThings", "active": s,
                    "start": "2026-01-01T00:00:00+01:00",
                    "end": "2099-01-01T00:00:00+01:00", "close": "2099-01-02T00:00:00+01:00",
                }))
                .unwrap();
                view(&gs).unwrap()
            })
            .collect();
        let mut book = Book::default();
        let typ = DoorType::MysteryDoor;
        book.add(
            &Command::LegendaryDungeonPickDoor { pos: 1, typ },
            Some(&views[0]),
            Some(&views[1]),
            Local::now(),
        );
        book.add(
            &Command::LegendaryDungeonEncounterLeave,
            Some(&views[1]),
            Some(&views[2]),
            Local::now(),
        );
        let life = &book.lives[0];
        assert!(!life.partial && life.floors() == 1, "{life:?}");
        assert!(matches!(&life.steps[0].what, What::Door { other, .. } if other == "Monster1"));
        assert_eq!(life.steps[1].what, What::Leave("MimicChest".into()));
    }
}
