//! Password lookup. Never logs the password or writes it to a file.
//!
//! macOS goes through the `security` tool: an entry made with it can be read
//! without a dialog, also after every rebuild of this program. Windows and
//! Linux use the system keyring.
use anyhow::{bail, Context, Result};

const SERVICE: &str = "sf-bot";

pub fn password_for(account: &str) -> Result<String> {
    match stored(account) {
        Ok(Some(pw)) => return Ok(pw),
        Ok(None) => {}
        Err(e) => log::warn!("system keyring: {e:#}"),
    }
    match std::env::var("SF_PASSWORD") {
        Ok(pw) if !pw.is_empty() => Ok(pw),
        _ => bail!(
            "No password for {account}. Store it once with `sf-bot password {account}` \
             or set SF_PASSWORD"
        ),
    }
}

#[cfg(target_os = "macos")]
fn stored(account: &str) -> Result<Option<String>> {
    let out = std::process::Command::new("/usr/bin/security")
        .args(["find-generic-password", "-s", SERVICE, "-a", account, "-w"])
        .output()
        .context("could not run `security`")?;
    if !out.status.success() {
        return Ok(None);
    }
    let pw = String::from_utf8(out.stdout)?;
    let pw = pw.strip_suffix('\n').unwrap_or(&pw).to_string();
    Ok((!pw.is_empty()).then_some(pw))
}

/// Asks for the password and stores it. Nothing is shown while typing.
#[cfg(target_os = "macos")]
pub fn store(account: &str) -> Result<()> {
    // Without a value after -w the tool asks for the password itself.
    let done = std::process::Command::new("/usr/bin/security")
        .args([
            "add-generic-password",
            "-U",
            "-s",
            SERVICE,
            "-a",
            account,
            "-w",
        ])
        .status()
        .context("could not run `security`")?;
    if !done.success() {
        bail!("the password was not stored");
    }
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn stored(account: &str) -> Result<Option<String>> {
    match keyring::Entry::new(SERVICE, account)?.get_password() {
        Ok(pw) => Ok((!pw.is_empty()).then_some(pw)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(e).context("could not read the password"),
    }
}

/// Asks for the password and stores it. Nothing is shown while typing.
#[cfg(not(target_os = "macos"))]
pub fn store(account: &str) -> Result<()> {
    let pw = rpassword::prompt_password(format!("Password for {account}: "))?;
    if pw.is_empty() {
        bail!("the password was not stored");
    }
    keyring::Entry::new(SERVICE, account)?.set_password(&pw)?;
    Ok(())
}
