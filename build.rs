//! Puts the commit and the build time into the program, so builds can be told
//! apart. Works without git too.
use std::{path::Path, process::Command, time::SystemTime};

fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).output().ok()?;
    let text = String::from_utf8(out.stdout).ok()?;
    out.status.success().then(|| text.trim().to_string())
}

fn main() {
    let mut commit = git(&["rev-parse", "--short", "HEAD"]).unwrap_or_default();
    let changed = git(&["status", "--porcelain", "--untracked-files=no"]);
    if changed.is_some_and(|c| !c.is_empty()) {
        commit.push('+');
    }
    let secs = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    println!("cargo:rustc-env=BUILD_COMMIT={commit}");
    println!("cargo:rustc-env=BUILD_SECS={secs}");
    for path in ["src", "Cargo.toml", "Cargo.lock", ".git/logs/HEAD"] {
        if Path::new(path).exists() {
            println!("cargo:rerun-if-changed={path}");
        }
    }
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        windows();
    }
}

/// Icon, version and manifest of the .exe.
fn windows() {
    println!("cargo:rerun-if-changed=assets");
    let mut res = winresource::WindowsResource::new();
    res.set_icon("assets/icon.ico")
        .set("ProductName", "SF-Bot")
        .set("FileDescription", "SF-Bot, a bot for Shakes & Fidget")
        .set("CompanyName", "sf-bot contributors (open source)")
        .set("LegalCopyright", "MIT License, sf-bot contributors")
        .set("InternalName", "sf-bot")
        .set("OriginalFilename", "sf-bot.exe")
        .set("Comments", "https://github.com/Seppel4201/sf-bot")
        .set_manifest(MANIFEST);
    res.compile().expect("could not add the icon");
    // Windows gives the main thread 1 MB, the other systems 8 MB. Same here.
    let gnu = std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("gnu");
    let stack = if gnu {
        "-Wl,--stack,8388608"
    } else {
        "/STACK:8388608"
    };
    println!("cargo:rustc-link-arg-bins={stack}");
    // Microsoft's loader for the web view is made for the MSVC toolchain. The
    // GNU one needs a library with another name and src/webview2.rs.
    if gnu && std::env::var_os("CARGO_FEATURE_WINDOW").is_some() {
        let lib = loader().expect("WebView2LoaderStatic.lib not found in the cargo registry");
        let out = std::env::var("OUT_DIR").expect("cargo sets it");
        std::fs::copy(lib, Path::new(&out).join("libwebview2static.a")).expect("could not copy");
        println!("cargo:rustc-link-search=native={out}");
    }
}

fn loader() -> Option<std::path::PathBuf> {
    let lock = std::fs::read_to_string("Cargo.lock").ok()?;
    let version = lock
        .split("name = \"webview2-com-sys\"\nversion = \"")
        .nth(1)?
        .split('"')
        .next()?;
    let home = std::env::var_os("CARGO_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| Some(std::path::PathBuf::from(std::env::var_os("HOME")?).join(".cargo")))?;
    std::fs::read_dir(home.join("registry/src"))
        .ok()?
        .flatten()
        .map(|d| {
            d.path().join(format!(
                "webview2-com-sys-{version}/x64/WebView2LoaderStatic.lib"
            ))
        })
        .find(|p| p.is_file())
}

const MANIFEST: &str = r#"<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
<dependency><dependentAssembly><assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0" processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*"/></dependentAssembly></dependency>
<trustInfo xmlns="urn:schemas-microsoft-com:asm.v3"><security><requestedPrivileges><requestedExecutionLevel level="asInvoker" uiAccess="false"/></requestedPrivileges></security></trustInfo>
<compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1"><application><supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/></application></compatibility>
</assembly>"#;
