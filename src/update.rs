//! Looks for a newer release on GitHub and, if the user wants it, puts it in the
//! place of this program. The old one stays next to it.
use crate::{config::Config, gui, startup};
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Mutex, MutexGuard},
    time::Duration,
};

const EVERY: Duration = Duration::from_secs(6 * 60 * 60);
const SUMS: &str = "SHA256SUMS.txt";
/// No release is nearly as big.
const MAX_BYTES: u64 = 200_000_000;
/// The new program waits for the old one to end if this is set.
const RESTART: &str = "SF_BOT_RESTART";

/// The file of a release for this computer, see release.yml.
const ASSET: Option<&str> = if cfg!(all(windows, target_arch = "x86_64")) {
    Some("sf-bot-windows-x86_64.exe")
} else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
    Some("sf-bot-macos-arm64.zip")
} else if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
    Some("sf-bot-macos-x86_64.zip")
} else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
    Some("sf-bot-linux-x86_64")
} else {
    None
};

/// Where releases come from. Tests use a server of their own.
struct Source {
    api: String,
    files: String,
    https: bool,
}
impl Source {
    fn github() -> Self {
        let repo = "Seppel4201/sf-bot";
        Self {
            api: format!("https://api.github.com/repos/{repo}/releases/latest"),
            files: format!("https://github.com/{repo}/releases/download/"),
            https: true,
        }
    }
    fn client(&self) -> Result<reqwest::Client> {
        Ok(reqwest::Client::builder()
            .user_agent("sf-bot")
            .https_only(self.https)
            .connect_timeout(Duration::from_secs(15))
            .read_timeout(Duration::from_secs(30))
            .build()?)
    }
}

#[derive(Debug, Clone, PartialEq)]
struct Release {
    version: String,
    notes: String,
    page: String,
    /// The program and the checksums, if there is one for this computer.
    files: Option<(String, String)>,
}

struct State {
    release: Option<Release>,
    loading: bool,
    /// The new program, ready for a restart.
    installed: Option<PathBuf>,
}
static STATE: Mutex<State> = Mutex::new(State {
    release: None,
    loading: false,
    installed: None,
});
fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// For the page. Null if this is the newest version.
pub fn view() -> Value {
    let s = state();
    let Some(r) = &s.release else {
        return Value::Null;
    };
    let step = match (&s.installed, s.loading) {
        (Some(_), _) => "ready",
        (None, true) => "loading",
        _ => "new",
    };
    json!({
        "version": r.version, "notes": r.notes, "page": r.page,
        "can_install": r.files.is_some(), "step": step,
    })
}

/// The update started this program, not the user or the system.
pub fn is_restart() -> bool {
    env::var_os(RESTART).is_some()
}

/// Looks now and then every few hours. Runs next to the GUI.
pub async fn watch() {
    gui::begin().await;
    loop {
        if Config::load().is_ok_and(|c| c.update_check) {
            if let Err(e) = check().await {
                startup::note(&format!("no update check: {e:#}"));
            }
        }
        tokio::time::sleep(EVERY).await;
    }
}

/// True if there is a newer version.
pub async fn check() -> Result<bool> {
    let found = latest(&Source::github(), env!("CARGO_PKG_VERSION")).await?;
    let mut s = state();
    // Not in the middle of an update.
    if !s.loading && s.installed.is_none() {
        s.release = found;
    }
    Ok(s.release.is_some())
}

async fn latest(from: &Source, own: &str) -> Result<Option<Release>> {
    let answer = from.client()?.get(&from.api).send().await?;
    // There is no release yet.
    if answer.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    let text = answer.error_for_status()?.text().await?;
    let found = parse(&serde_json::from_str(&text)?, &from.files)?;
    Ok(found.filter(|r| number(&r.version) > number(own)))
}

/// "1.2.3" as something to compare. None for everything else, and None is the smallest.
fn number(version: &str) -> Option<[u32; 3]> {
    let parts: Option<Vec<u32>> = version.split('.').map(|p| p.parse().ok()).collect();
    parts?.try_into().ok()
}

fn parse(v: &Value, files: &str) -> Result<Option<Release>> {
    let text = |key: &str| v[key].as_str().unwrap_or_default().to_string();
    if v["draft"] == true || v["prerelease"] == true {
        return Ok(None);
    }
    let tag = text("tag_name");
    let version = tag.strip_prefix('v').unwrap_or(&tag).to_string();
    ensure!(
        number(&version).is_some(),
        "the release has an unknown version"
    );
    let file = |name: &str| {
        let all = v["assets"].as_array()?;
        let one = all.iter().find(|a| a["name"] == name)?;
        let url = one["browser_download_url"].as_str()?;
        // Nothing from anywhere else.
        url.starts_with(files).then(|| url.to_string())
    };
    let page = text("html_url");
    Ok(Some(Release {
        version,
        notes: text("body").chars().take(4000).collect(),
        page: if page.starts_with("https://github.com/") {
            page
        } else {
            String::new()
        },
        files: ASSET.and_then(|name| Some((file(name)?, file(SUMS)?))),
    }))
}

/// Downloads, checks and swaps. Only after a click of the user.
pub async fn install() -> Result<()> {
    let release = {
        let mut s = state();
        ensure!(!s.loading, "the update is already being loaded");
        ensure!(s.installed.is_none(), "the update is already installed");
        let release = s.release.clone().context("there is no update")?;
        s.loading = true;
        release
    };
    let result = async {
        let target = Target::of(&env::current_exe()?)?;
        put(&Source::github(), &release, &target).await?;
        Ok(target.program)
    }
    .await;
    let mut s = state();
    s.loading = false;
    match result {
        Ok(program) => {
            startup::note(&format!("installed version {}", release.version));
            s.installed = Some(program);
            Ok(())
        }
        Err(e) => {
            startup::note(&format!("update failed: {e:#}"));
            Err(e)
        }
    }
}

/// Ends this program and starts the new one, which goes on with the bot.
pub fn restart() -> Result<()> {
    let program = state().installed.clone().context("there is no update")?;
    std::thread::spawn(move || {
        let plays = gui::plays_by_itself();
        gui::stop_and_wait(Duration::from_secs(90));
        if gui::is_running() {
            startup::note("no restart, the bot did not stop in time");
            return;
        }
        if plays {
            gui::resume_later();
        }
        let new = std::process::Command::new(&program)
            .args(env::args_os().skip(1))
            .env(RESTART, "1")
            .spawn();
        match new {
            Ok(_) => {
                startup::note("restart with the new version");
                if !gui::wish(gui::Wish::Exit) {
                    std::process::exit(0);
                }
            }
            Err(e) => startup::note(&format!("the new version does not start: {e}")),
        }
    });
    Ok(())
}

/// What gets replaced: the program or the whole .app around it.
#[derive(Debug, PartialEq)]
struct Target {
    program: PathBuf,
    whole: PathBuf,
}
impl Target {
    fn of(program: &Path) -> Result<Self> {
        ensure!(
            !program.to_string_lossy().contains("/AppTranslocation/"),
            "move SF-Bot.app to another folder first and open it again"
        );
        let app = program
            .ancestors()
            .nth(3)
            .filter(|a| program.starts_with(a.join("Contents/MacOS")))
            .filter(|a| a.extension().is_some_and(|e| e == "app"));
        Ok(Self {
            program: program.into(),
            whole: app.unwrap_or(program).into(),
        })
    }
}

/// "a/sf-bot.exe" and "old" give "a/sf-bot.old.exe".
fn beside(path: &Path, word: &str) -> PathBuf {
    let name = path.file_stem().unwrap_or_default().to_string_lossy();
    path.with_file_name(match path.extension() {
        Some(e) => format!("{name}.{word}.{}", e.to_string_lossy()),
        None => format!("{name}.{word}"),
    })
}

fn remove(path: &Path) -> std::io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(_) => Ok(()),
    }
}

async fn put(from: &Source, release: &Release, target: &Target) -> Result<()> {
    let (file, sums) = release
        .files
        .as_ref()
        .context("there is no file for this computer")?;
    // On the same disk, so the swap is only a change of names.
    let name = target.whole.file_name().unwrap_or_default();
    let work = target
        .whole
        .with_file_name(format!("{}.update", name.to_string_lossy()));
    remove(&work)?;
    fs::create_dir(&work).context("the folder of the program can not be written to")?;
    let result = put_with(from, file, sums, target, &work).await;
    let _ = remove(&work);
    result
}

async fn put_with(
    from: &Source,
    file: &str,
    sums: &str,
    target: &Target,
    work: &Path,
) -> Result<()> {
    let client = from.client()?;
    let name = file.rsplit('/').next().unwrap_or_default();
    let list = client.get(sums).send().await?.error_for_status()?;
    let list = list.text().await?;
    let wanted = sum_of(&list, name).context("the release has no checksum for this file")?;
    let loaded = work.join(name);
    let real = download(&client, file, &loaded).await?;
    ensure!(
        real.eq_ignore_ascii_case(&wanted),
        "the checksum of the download is wrong, nothing was changed"
    );
    let is_app = target.whole != target.program;
    let (new, program) = if name.ends_with(".zip") {
        let status = tokio::process::Command::new("/usr/bin/ditto")
            .args(["-x", "-k"])
            .args([&loaded, work])
            .status()
            .await?;
        ensure!(status.success(), "the download could not be unpacked");
        let app = work.join("SF-Bot.app");
        let program = app.join("Contents/MacOS/sf-bot");
        (if is_app { app } else { program.clone() }, program)
    } else {
        (loaded.clone(), loaded)
    };
    #[cfg(unix)]
    fs::set_permissions(
        &program,
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )?;
    // Better find out now than after the swap.
    let start = tokio::process::Command::new(&program)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .status();
    let started = tokio::time::timeout(Duration::from_secs(60), start).await;
    ensure!(
        matches!(started, Ok(Ok(s)) if s.success()),
        "the new version does not start here, nothing was changed"
    );
    swap(&target.whole, &new)
}

/// Windows lets a running program be renamed, but not overwritten.
fn swap(now: &Path, new: &Path) -> Result<()> {
    let old = beside(now, "old");
    remove(&old).context("the old version next to the program is still in use")?;
    fs::rename(now, &old).context("the program could not be renamed")?;
    if let Err(e) = fs::rename(new, now) {
        fs::rename(&old, now).context("the program is now called .old, please rename it")?;
        bail!("the new version could not be put in place: {e}");
    }
    Ok(())
}

/// The line for this file in the format of sha256sum.
fn sum_of(list: &str, name: &str) -> Option<String> {
    list.lines().find_map(|l| {
        let (sum, file) = l.split_once(char::is_whitespace)?;
        let file = file.trim_start().trim_start_matches('*');
        let good = sum.len() == 64 && sum.chars().all(|c| c.is_ascii_hexdigit());
        (file == name && good).then(|| sum.to_string())
    })
}

async fn download(client: &reqwest::Client, url: &str, to: &Path) -> Result<String> {
    let mut answer = client.get(url).send().await?.error_for_status()?;
    let mut f = fs::File::create(to)?;
    let (mut hash, mut size) = (Sha256::new(), 0);
    while let Some(part) = answer.chunk().await? {
        size += part.len() as u64;
        ensure!(size <= MAX_BYTES, "the download is too big");
        hash.update(&part);
        f.write_all(&part)?;
    }
    f.sync_all()?;
    Ok(format!("{:x}", hash.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(tag: &str, files: &str) -> Value {
        let url = |n: &str| json!({"name": n, "browser_download_url": format!("{files}{tag}/{n}")});
        json!({
            "tag_name": tag, "body": "New things", "draft": false, "prerelease": false,
            "html_url": "https://github.com/x/y/releases/tag/v9",
            "assets": [url(ASSET.unwrap_or("none")), url(SUMS)],
        })
    }

    #[test]
    fn only_higher_versions_are_newer() {
        assert!(number("0.2.0") > number("0.1.9"));
        assert!(number("0.10.0") > number("0.9.0"));
        assert!(number("1.0.0") > number("0.99.99"));
        assert_eq!(number("0.1.0"), number("0.1.0"));
        for bad in ["", "1.0", "1.0.0-beta", "1.0.0.0", "next"] {
            assert_eq!(number(bad), None, "{bad}");
        }
    }

    #[test]
    fn takes_files_only_from_the_own_releases() {
        let own = "https://github.com/Seppel4201/sf-bot/releases/download/";
        let good = parse(&release("v9.0.0", own), own).unwrap().unwrap();
        assert_eq!(good.version, "9.0.0");
        assert_eq!(good.files.is_some(), ASSET.is_some());
        let bad = release("v9.0.0", "https://example.com/");
        assert_eq!(parse(&bad, own).unwrap().unwrap().files, None);
        let mut early = release("v9.0.0", own);
        early["prerelease"] = json!(true);
        assert_eq!(parse(&early, own).unwrap(), None);
        assert!(parse(&release("latest", own), own).is_err());
    }

    #[test]
    fn reads_the_list_of_checksums() {
        let sum = "a".repeat(64);
        let list = format!("{sum}  one\n{} *two.exe\nabc  three\n", "b".repeat(64));
        assert_eq!(sum_of(&list, "one"), Some(sum));
        assert!(sum_of(&list, "two.exe").is_some());
        assert_eq!(sum_of(&list, "three"), None);
        assert_eq!(sum_of(&list, "two"), None);
    }

    #[test]
    fn the_release_has_the_files_this_looks_for() {
        let yml = include_str!("../.github/workflows/release.yml");
        assert!(yml.contains(SUMS));
        // The page shows no more than that.
        let news = include_str!("../CHANGELOG.md");
        let own = format!("\n## {}\n", env!("CARGO_PKG_VERSION"));
        let news = news.replace("\r\n", "\n");
        let part = news.split(&own).nth(1).expect("this version has no notes");
        let part = part.split("\n## ").next().unwrap();
        assert!(part.trim().len() > 20 && part.chars().count() <= 4000);
        if let Some(name) = ASSET {
            let made = name.strip_suffix(".zip").unwrap_or(name);
            assert!(yml.contains(&format!("name: {made} }}")), "{made}");
        }
    }

    #[test]
    fn replaces_the_whole_app() {
        let app = Target::of(Path::new("/x/SF-Bot.app/Contents/MacOS/sf-bot")).unwrap();
        assert_eq!(app.whole, Path::new("/x/SF-Bot.app"));
        let file = Target::of(Path::new("/x/y/z/sf-bot.exe")).unwrap();
        assert_eq!(file.whole, file.program);
        assert!(Target::of(Path::new("/a/AppTranslocation/b/SF-Bot.app/x")).is_err());
        assert_eq!(
            beside(Path::new("a/sf-bot.exe"), "old"),
            Path::new("a/sf-bot.old.exe")
        );
        assert_eq!(
            beside(Path::new("a/sf-bot"), "old"),
            Path::new("a/sf-bot.old")
        );
    }

    /// From the answer of the server to the swap, with a made-up GitHub.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_whole_update_from_a_made_up_server() {
        use axum::{extract::State as Data, routing::get, Router};
        use std::sync::Arc;
        let Some(name) = ASSET else { return };
        let dir = env::temp_dir().join(format!("sf-bot-update-{}", std::process::id()));
        let _ = remove(&dir);
        fs::create_dir_all(&dir).unwrap();

        let script = |exit: u8| format!("#!/bin/sh\n# new\nexit {exit}\n");
        let pack = |script: String| {
            if !name.ends_with(".zip") {
                return script.into_bytes();
            }
            let app = dir.join("made/SF-Bot.app");
            fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
            fs::write(app.join("Contents/MacOS/sf-bot"), script).unwrap();
            let zip = dir.join("made.zip");
            let ok = std::process::Command::new("/usr/bin/ditto")
                .args(["-c", "-k", "--keepParent"])
                .args([&app, &zip])
                .status();
            assert!(ok.unwrap().success());
            fs::read(zip).unwrap()
        };

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let from = Source {
            api: format!("{base}/latest"),
            files: format!("{base}/files/"),
            https: false,
        };
        type Files = Arc<Mutex<(Vec<u8>, String)>>;
        let files: Files = Arc::default();
        let info = release("v9.0.0", &from.files).to_string();
        let app = Router::new()
            .route("/latest", get(move || async { info }))
            .route(
                &format!("/files/v9.0.0/{name}"),
                get(|Data(f): Data<Files>| async move { f.lock().unwrap().0.clone() }),
            )
            .route(
                &format!("/files/v9.0.0/{SUMS}"),
                get(|Data(f): Data<Files>| async move { f.lock().unwrap().1.clone() }),
            )
            .with_state(files.clone());
        tokio::spawn(async move { axum::serve(listener, app).await });

        assert_eq!(latest(&from, "9.0.0").await.unwrap(), None);
        let new = latest(&from, "0.1.0").await.unwrap().unwrap();
        let serve = |bytes: Vec<u8>, sum: Option<String>| {
            let sum = sum.unwrap_or_else(|| format!("{:x}", Sha256::digest(&bytes)));
            *files.lock().unwrap() = (bytes, format!("{sum}  {name}\n"));
        };
        let program = dir.join("my sf-bot");
        fs::write(&program, "the old one").unwrap();
        let target = Target::of(&program).unwrap();

        // A wrong checksum or a program that does not start changes nothing.
        serve(pack(script(0)), Some("0".repeat(64)));
        let e = put(&from, &new, &target).await.unwrap_err();
        assert!(e.to_string().contains("checksum"), "{e}");
        serve(pack(script(3)), None);
        let e = put(&from, &new, &target).await.unwrap_err();
        assert!(e.to_string().contains("does not start"), "{e}");
        assert_eq!(fs::read_to_string(&program).unwrap(), "the old one");

        // Twice, because the old one of the first time is in the way then.
        for old in ["the old one".to_string(), script(0)] {
            serve(pack(script(0)), None);
            put(&from, &new, &target).await.unwrap();
            assert_eq!(fs::read_to_string(&program).unwrap(), script(0));
            let kept = fs::read_to_string(dir.join("my sf-bot.old")).unwrap();
            assert_eq!(kept, old);
        }

        // On a Mac the whole bundle is swapped.
        if name.ends_with(".zip") {
            let inner = dir.join("SF-Bot.app/Contents/MacOS/sf-bot");
            fs::create_dir_all(inner.parent().unwrap()).unwrap();
            fs::write(&inner, "the old one").unwrap();
            put(&from, &new, &Target::of(&inner).unwrap())
                .await
                .unwrap();
            assert_eq!(fs::read_to_string(&inner).unwrap(), script(0));
            let kept = dir.join("SF-Bot.old.app/Contents/MacOS/sf-bot");
            assert_eq!(fs::read_to_string(kept).unwrap(), "the old one");
        }
        // Nothing is left over.
        let mut left: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .map(|f| f.unwrap().file_name().into_string().unwrap())
            .filter(|n| !n.starts_with("made") && !n.starts_with("SF-Bot"))
            .collect();
        left.sort();
        assert_eq!(left, ["my sf-bot", "my sf-bot.old"]);
        fs::remove_dir_all(&dir).unwrap();
    }
}
