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
    // Started by a double click: the window would close before anyone can read this.
    if let (Err(e), 1) = (&result, env::args().count()) {
        note(&format!("ERROR: {e:#}"));
        eprintln!("\nError: {e:#}");
        eprintln!("Details: {}", file().display());
        eprintln!("Press Enter to close.");
        let _ = std::io::stdin().read_line(&mut String::new());
    }
    result
}
