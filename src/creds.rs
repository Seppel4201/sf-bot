//! Password lookup. Never logs or stores the password.
use anyhow::{bail, Context, Result};
use std::process::Command;

pub const KEYCHAIN_SERVICE: &str = "sf-bot";

pub fn password_for(username: &str) -> Result<String> {
    if let Ok(pw) = std::env::var("SF_PASSWORD") {
        if !pw.is_empty() {
            return Ok(pw);
        }
    }
    if cfg!(target_os = "macos") {
        let out = Command::new("security")
            .args(["find-generic-password", "-s", KEYCHAIN_SERVICE, "-a", username, "-w"])
            .output()
            .context("could not run `security`")?;
        if out.status.success() {
            let pw = String::from_utf8(out.stdout)?.trim_end().to_string();
            if !pw.is_empty() {
                return Ok(pw);
            }
        }
        bail!(
            "No password in keychain. Add it once with:\n  security add-generic-password -s {KEYCHAIN_SERVICE} -a {username} -w"
        );
    }
    bail!("Set SF_PASSWORD or run on macOS with the keychain entry")
}
