//! Makes a failed start visible: a log of its own, and the window stays open.
use anyhow::{bail, Result};
use chrono::{DateTime, Local};
use std::{env, fs, io::Write, path::PathBuf};

/// For example "0.1.0 (9cd0d6e, 2026-12-19 16:14)".
pub fn version() -> String {
    let built = env!("BUILD_SECS")
        .parse()
        .ok()
        .and_then(|secs| DateTime::from_timestamp(secs, 0))
        .map(|t| t.with_timezone(&Local).format("%Y-%m-%d %H:%M").to_string());
    let parts = [env!("BUILD_COMMIT").to_string(), built.unwrap_or_default()];
    let parts: Vec<_> = parts.into_iter().filter(|p| !p.is_empty()).collect();
    format!("{} ({})", env!("CARGO_PKG_VERSION"), parts.join(", "))
}

/// In the data folder, or in the temp folder if that one is the problem.
fn file() -> PathBuf {
    if crate::home::is_ready() {
        if let Ok(dir) = env::current_dir() {
            return dir.join("logs").join("startup.log");
        }
    }
    env::temp_dir().join("sf-bot-startup.log")
}

pub fn note(text: &str) {
    let path = file();
    let write = || -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let big = fs::metadata(&path).is_ok_and(|m| m.len() > 200_000);
        let mut f = fs::OpenOptions::new()
            .create(true)
            .write(true)
            .append(!big)
            .truncate(big)
            .open(&path)?;
        writeln!(f, "{} {text}", Local::now().format("%Y-%m-%d %H:%M:%S"))
    };
    // Must never be the reason that the program does not start.
    let _ = write();
}

/// Started by a double click or by the system, so there is no console.
pub fn by_itself() -> bool {
    env::args().count() == 1 || crate::autostart::is_active()
}

/// Runs the program. Errors and panics end up on the screen and in the log.
pub fn run(main: impl FnOnce() -> Result<()>) -> Result<()> {
    std::panic::set_hook(Box::new(|info| {
        eprintln!("{info}");
        note(&format!("PANIC: {info}"));
    }));
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(main));
    let result = match result {
        Ok(r) => r,
        Err(_) => (|| bail!("the program crashed, this is a bug"))(),
    };
    if let Err(e) = &result {
        let first = env::args().nth(1);
        match first.as_deref() {
            // Nobody could read it on a console.
            _ if by_itself() => {
                note(&format!("ERROR: {e:#}"));
                let text = format!("{e:#}\n\nDetails: {}", file().display());
                #[cfg(feature = "window")]
                crate::window::error(&text);
                wait(&text);
            }
            Some("--browser") => {
                note(&format!("ERROR: {e:#}"));
                wait(&format!("{e:#}"));
            }
            _ => {}
        }
    }
    result
}

fn wait(text: &str) {
    if cfg!(all(feature = "window", windows)) && by_itself() {
        return;
    }
    eprintln!("\nError: {text}");
    if std::io::IsTerminal::is_terminal(&std::io::stdin()) {
        eprintln!("Press Enter to close.");
        let _ = std::io::stdin().read_line(&mut String::new());
    }
}

/// The .exe is a window program, so Windows gives it no console. Commands use
/// the one they were typed in, `--browser` gets its own.
#[cfg(windows)]
pub fn console() {
    #[link(name = "kernel32")]
    extern "system" {
        fn AttachConsole(process: u32) -> i32;
        fn AllocConsole() -> i32;
    }
    const PARENT: u32 = u32::MAX;
    let first = env::args().nth(1);
    // SAFETY: both calls have no requirements.
    unsafe {
        if first.is_some() && AttachConsole(PARENT) == 0 && first.as_deref() == Some("--browser") {
            AllocConsole();
        }
    }
}
#[cfg(not(windows))]
pub fn console() {}
