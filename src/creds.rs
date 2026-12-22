//! Password lookup. Never logs the password or writes it to a file.
//!
//! macOS goes through the `security` tool: an entry made with it can be read
//! without a dialog, also after every rebuild of this program. Windows and
//! Linux use the system keyring.
use anyhow::{bail, Context, Result};

const SERVICE: &str = "sf-bot";

/// None if there is no password. An error means that the keyring did not
/// answer, for example because it is still locked right after the computer started.
/// `only_account`: SF_PASSWORD is a single password, so it is used only if it
/// can not go to the wrong account.
pub fn password_for(account: &str, only_account: bool) -> Result<Option<String>> {
    let found = stored(SERVICE, account);
    if let Ok(Some(pw)) = found {
        return Ok(Some(pw));
    }
    if let Err(e) = &found {
        log::warn!("system keyring: {e:#}");
    }
    match std::env::var("SF_PASSWORD") {
        Ok(pw) if only_account && !pw.is_empty() => Ok(Some(pw)),
        _ => found,
    }
}

/// Puts a password into the system keyring and checks that it arrived.
pub fn store(account: &str, password: &str) -> Result<()> {
    write(SERVICE, account, password)
}

pub fn forget(account: &str) -> Result<()> {
    remove(SERVICE, account)
}

/// Asks for the password in the terminal. Nothing is shown while typing.
pub fn ask_and_store(account: &str) -> Result<()> {
    let pw = rpassword::prompt_password(format!("Password for {account}: "))?;
    if pw.is_empty() {
        bail!("the password was not stored");
    }
    store(account, &pw)
}

#[cfg(target_os = "macos")]
fn security(args: &[&str]) -> Result<std::process::Output> {
    std::process::Command::new("/usr/bin/security")
        .args(args)
        .output()
        .context("could not run `security`")
}

#[cfg(target_os = "macos")]
fn stored(service: &str, account: &str) -> Result<Option<String>> {
    let args = ["find-generic-password", "-s", service, "-a", account];
    let out = security(&[&args[..], &["-w"]].concat())?;
    // The code of the tool for "there is no such entry".
    const NOT_FOUND: i32 = 44;
    match out.status.code() {
        Some(0) => {}
        Some(NOT_FOUND) => return Ok(None),
        code => bail!("the keychain did not answer (code {code:?})"),
    }
    let pw = String::from_utf8(out.stdout)?;
    let pw = pw.strip_suffix('\n').unwrap_or(&pw).to_string();
    // The tool prints passwords with umlauts and the like as hex, without
    // saying so. Only the -g output tells the two apart.
    if let Some(text) = from_hex(&pw) {
        let out = security(&[&args[..], &["-g"]].concat())?;
        if String::from_utf8_lossy(&out.stderr).starts_with("password: 0x") {
            return Ok(Some(text));
        }
    }
    Ok((!pw.is_empty()).then_some(pw))
}

#[cfg(target_os = "macos")]
fn from_hex(s: &str) -> Option<String> {
    if s.is_empty() || !s.is_ascii() || s.len() % 2 != 0 {
        return None;
    }
    let bytes: Option<Vec<u8>> = (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok())
        .collect();
    String::from_utf8(bytes?).ok()
}

/// The password goes through stdin, so it never shows up in the process list.
#[cfg(target_os = "macos")]
fn write(service: &str, account: &str, password: &str) -> Result<()> {
    use std::{io::Write, process::Stdio};
    if account.contains(|c: char| c.is_control() || c == '"' || c == '\\') {
        bail!("this account name can not be stored");
    }
    let hex: String = password.bytes().map(|b| format!("{b:02x}")).collect();
    let mut tool = std::process::Command::new("/usr/bin/security")
        .arg("-i")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .context("could not run `security`")?;
    let line = format!("add-generic-password -U -s \"{service}\" -a \"{account}\" -X {hex}\n");
    tool.stdin
        .take()
        .context("no stdin")?
        .write_all(line.as_bytes())?;
    tool.wait()?;
    if stored(service, account)?.as_deref() != Some(password) {
        bail!("the keychain did not take the password");
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn remove(service: &str, account: &str) -> Result<()> {
    // Fails if there is none, which is fine.
    security(&["delete-generic-password", "-s", service, "-a", account])?;
    let left = security(&["find-generic-password", "-s", service, "-a", account])?;
    if left.status.success() {
        bail!("could not delete the password");
    }
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn stored(service: &str, account: &str) -> Result<Option<String>> {
    match keyring::Entry::new(service, account)?.get_password() {
        Ok(pw) => Ok((!pw.is_empty()).then_some(pw)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(e).context("could not read the password"),
    }
}

#[cfg(not(target_os = "macos"))]
fn write(service: &str, account: &str, password: &str) -> Result<()> {
    keyring::Entry::new(service, account)?
        .set_password(password)
        .context("the system keyring did not take the password")
}

#[cfg(not(target_os = "macos"))]
fn remove(service: &str, account: &str) -> Result<()> {
    match keyring::Entry::new(service, account)?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(e).context("could not delete the password"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Uses the real system keyring with a service of its own and cleans up:
    /// `cargo test -- --ignored`
    #[test]
    #[ignore = "needs an unlocked system keyring"]
    fn keyring_round_trip() {
        let (service, account) = ("sf-bot-selftest", "me@s1.sfgame.eu");
        for pw in ["simple", "a b\"c\\d'$x", "deadbeef", "Grüße€", "0x41"] {
            write(service, account, pw).unwrap();
            assert_eq!(stored(service, account).unwrap().as_deref(), Some(pw));
        }
        remove(service, account).unwrap();
        assert_eq!(stored(service, account).unwrap(), None);
        remove(service, account).unwrap();
    }
}
