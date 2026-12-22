//! Starts the program when the user logs in to the computer, if they want
//! that. Windows gets a value under "Run" in the registry of the user, macOS a
//! launch agent and Linux a desktop entry. None of them needs admin rights.
use anyhow::{ensure, Context, Result};
use std::{env, path::Path};

/// The first argument of such a start. The second one is the data folder,
/// because the current folder is a different one then.
pub const FLAG: &str = "--autostart";
const NAME: &str = "sf-bot";

/// The system started the program, not a click. So the window stays closed.
pub fn is_active() -> bool {
    env::args().nth(1).as_deref() == Some(FLAG)
}

/// Before anything else, so that the bot finds the same data folder later.
pub fn enter() {
    if let Some(home) = env::args_os().nth(2).filter(|_| is_active()) {
        env::set_var("SF_BOT_HOME", home);
    }
}

pub fn is_on() -> bool {
    matches!(system::read(NAME), Ok(Some(_)))
}

pub fn set(on: bool) -> Result<()> {
    if on {
        system::write(NAME, &own_text()?)
    } else {
        system::remove(NAME)
    }
}

/// The copy that was opened last is the one that starts, also after it moved.
pub fn refresh() {
    if cfg!(debug_assertions) {
        return;
    }
    let renew = || -> Result<()> {
        let (now, want) = (system::read(NAME)?, own_text()?);
        if now.is_some_and(|t| t != want) {
            system::write(NAME, &want)?;
        }
        Ok(())
    };
    if let Err(e) = renew() {
        crate::startup::note(&format!("autostart: {e:#}"));
    }
}

fn own_text() -> Result<String> {
    let (program, home) = (env::current_exe()?, env::current_dir()?);
    let path = |p: &Path| p.to_str().map(String::from).context("odd folder name");
    let (program, home) = (path(&program)?, path(&home)?);
    ensure!(
        !program.contains("/AppTranslocation/"),
        "move SF-Bot.app to another folder first and open it again"
    );
    ensure!(
        !program.contains(char::is_control) && !home.contains(char::is_control),
        "odd folder name"
    );
    text(&program, &home)
}

#[cfg(all(unix, not(target_os = "macos")))]
use desktop_entry as text;
#[cfg(target_os = "macos")]
use launch_agent as text;
#[cfg(windows)]
use run_line as text;

#[cfg(any(test, windows))]
fn run_line(program: &str, home: &str) -> Result<String> {
    // A backslash at the end would take the quote away.
    let end = if home.ends_with('\\') { "\\" } else { "" };
    let line = format!("\"{program}\" {FLAG} \"{home}{end}\"");
    ensure!(
        line.encode_utf16().count() <= 260,
        "the path of the program is too long, move it to a shorter one"
    );
    Ok(line)
}

/// Without AbandonProcessGroup macOS would end the bot together with the window.
#[cfg(any(test, target_os = "macos"))]
fn launch_agent(program: &str, home: &str) -> Result<String> {
    let safe = |s: &str| {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    };
    let (program, home) = (safe(program), safe(home));
    Ok(format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key>
	<string>sf-bot.autostart</string>
	<key>ProgramArguments</key>
	<array>
		<string>{program}</string>
		<string>{FLAG}</string>
		<string>{home}</string>
	</array>
	<key>RunAtLoad</key>
	<true/>
	<key>AbandonProcessGroup</key>
	<true/>
	<key>ProcessType</key>
	<string>Interactive</string>
</dict>
</plist>
"#
    ))
}

#[cfg(any(test, all(unix, not(target_os = "macos"))))]
fn desktop_entry(program: &str, home: &str) -> Result<String> {
    // Quoted for the command line first, then for the file.
    let quoted = |s: &str| {
        let mut out = String::from("\"");
        for c in s.chars() {
            match c {
                '\\' => out.push_str(r"\\\\"),
                '"' | '`' | '$' => {
                    out.push_str(r"\\");
                    out.push(c);
                }
                '%' => out.push_str("%%"),
                _ => out.push(c),
            }
        }
        out.push('"');
        out
    };
    let (program, home) = (quoted(program), quoted(home));
    Ok(format!(
        "[Desktop Entry]\nType=Application\nName=SF-Bot\nExec={program} {FLAG} {home}\nTerminal=false\n"
    ))
}

#[cfg(windows)]
mod system {
    use super::*;
    use windows_registry::{Key, CURRENT_USER};

    const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    /// Here the task manager notes what the user switched off.
    const APPROVED: &str =
        r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
    const NOT_FOUND: i32 = 0x8007_0002_u32 as i32;

    fn drop_value(key: &Key, name: &str) -> Result<()> {
        match key.remove_value(name) {
            Err(e) if e.code().0 != NOT_FOUND => Err(e.into()),
            _ => Ok(()),
        }
    }

    pub fn read(name: &str) -> Result<Option<String>> {
        let text = match CURRENT_USER.create(RUN)?.get_string(name) {
            Ok(t) => t,
            Err(e) if e.code().0 == NOT_FOUND => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let state = CURRENT_USER
            .open(APPROVED)
            .and_then(|k| k.get_value(name))
            .ok();
        // An odd first byte means switched off.
        let off = state.is_some_and(|v| v.first().is_some_and(|b| b % 2 == 1));
        Ok((!off).then_some(text))
    }

    pub fn write(name: &str, text: &str) -> Result<()> {
        CURRENT_USER.create(RUN)?.set_string(name, text)?;
        allow(name)
    }

    pub fn remove(name: &str) -> Result<()> {
        drop_value(&CURRENT_USER.create(RUN)?, name)?;
        allow(name)
    }

    fn allow(name: &str) -> Result<()> {
        drop_value(&CURRENT_USER.create(APPROVED)?, name)
    }
}

#[cfg(not(windows))]
mod system {
    use super::*;
    use std::{fs, io::ErrorKind, path::PathBuf};

    pub fn file(name: &str) -> Result<PathBuf> {
        let dirs = directories::BaseDirs::new().context("no home folder")?;
        Ok(if cfg!(target_os = "macos") {
            let agents = dirs.home_dir().join("Library/LaunchAgents");
            agents.join(format!("{name}.autostart.plist"))
        } else {
            let entries = dirs.config_dir().join("autostart");
            entries.join(format!("{name}.desktop"))
        })
    }

    pub fn read(name: &str) -> Result<Option<String>> {
        let text = match fs::read_to_string(file(name)?) {
            Ok(t) => t,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        // This is how a Linux desktop switches an entry off.
        let off = |l: &str| l == "Hidden=true" || l == "X-GNOME-Autostart-enabled=false";
        Ok((!text.lines().any(off)).then_some(text))
    }

    /// The system reads the file at the next login, nothing starts right now.
    pub fn write(name: &str, text: &str) -> Result<()> {
        let file = file(name)?;
        fs::create_dir_all(file.parent().context("no folder")?)?;
        fs::write(&file, text).with_context(|| format!("could not write {}", file.display()))
    }

    pub fn remove(name: &str) -> Result<()> {
        match fs::remove_file(file(name)?) {
            Err(e) if e.kind() != ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn odd_paths_stay_whole() {
        let line = run_line(r"C:\My Games\sf-bot.exe", r"D:\").unwrap();
        assert_eq!(line, r#""C:\My Games\sf-bot.exe" --autostart "D:\\""#);
        assert!(run_line(&"x".repeat(250), "home").is_err());
        let agent = launch_agent("/Apps/A & B/sf-bot", "/home/<me>").unwrap();
        assert!(agent.contains("<string>/Apps/A &amp; B/sf-bot</string>"));
        assert!(agent.contains("<string>/home/&lt;me&gt;</string>"));
        let entry = desktop_entry("/a b/100%/$x", r"/c\d").unwrap();
        let want = r#"Exec="/a b/100%%/\\$x" --autostart "/c\\\\d""#;
        assert!(entry.lines().any(|l| l == want), "{entry}");
    }

    /// Uses the real place of the system with a name of its own and cleans up:
    /// `cargo test -- --ignored autostart`
    #[test]
    #[ignore = "changes the autostart of this user for a moment"]
    fn on_and_off_for_real() {
        const NAME: &str = "sf-bot-selftest";
        system::remove(NAME).unwrap();
        assert_eq!(system::read(NAME).unwrap(), None);
        let text = own_text().unwrap();
        system::write(NAME, &text).unwrap();
        assert_eq!(system::read(NAME).unwrap(), Some(text));
        #[cfg(target_os = "macos")]
        {
            let mut lint = std::process::Command::new("/usr/bin/plutil");
            lint.arg("-lint").arg(system::file(NAME).unwrap());
            assert!(lint.status().unwrap().success());
        }
        system::remove(NAME).unwrap();
        assert_eq!(system::read(NAME).unwrap(), None);
        system::remove(NAME).unwrap();
    }
}
