//! The folder with config, states and logs. All paths in the program are
//! relative to it.
use anyhow::{Context, Result};
use std::{env, fs, path::PathBuf};

const EXAMPLE: &str = include_str!("../config.example.toml");

/// A config.toml next to the program or in the current folder wins, which is
/// handy for development. Everyone else gets a folder of the system, made on
/// the first start.
fn find() -> Result<PathBuf> {
    let exe = env::current_exe()?;
    let near = exe
        .parent()
        .map(PathBuf::from)
        .into_iter()
        .chain(env::current_dir());
    for dir in near {
        if dir.join("config.toml").is_file() {
            return Ok(dir);
        }
    }
    let dirs = directories::ProjectDirs::from("", "", "sf-bot").context("no home folder")?;
    Ok(dirs.data_dir().to_path_buf())
}

pub fn enter() -> Result<()> {
    let dir = match env::var_os("SF_BOT_HOME") {
        Some(dir) => PathBuf::from(dir),
        None => find()?,
    };
    prepare(&dir).with_context(|| format!("could not use the folder {}", dir.display()))?;
    env::set_current_dir(&dir)?;
    Ok(())
}

fn prepare(dir: &std::path::Path) -> Result<()> {
    fs::create_dir_all(dir)?;
    let config = dir.join("config.toml");
    if !config.exists() {
        fs::write(config, EXAMPLE)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    #[test]
    fn the_first_start_makes_a_safe_config_and_keeps_it_later() {
        let dir = env::temp_dir().join(format!("sf-bot-home-{}", std::process::id()));
        prepare(&dir).unwrap();
        let file = dir.join("config.toml");
        let cfg = Config::parse(&fs::read_to_string(&file).unwrap()).unwrap();
        assert!(cfg.dry_run && !cfg.spend_mushrooms && cfg.accounts.is_empty());
        fs::write(&file, "dry_run = false").unwrap();
        prepare(&dir).unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "dry_run = false");
        fs::remove_dir_all(dir).unwrap();
    }
}
