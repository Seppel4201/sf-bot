# sf-bot

Shakes & Fidget bot built on [sf-api](https://github.com/the-marenga/sf-api) (MIT).

Use only with a test account. Automation likely breaks the game's terms and can get an account banned.

## Setup (macOS)

1. Install Rust: `curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh`
2. Store the password once in the keychain (you will be asked for it, nothing is echoed):
   `security add-generic-password -s sf-bot -a your-account -w`
3. `cp config.example.toml config.toml`
4. `cargo run --release -- explore` (rust-toolchain.toml picks nightly automatically; sf-api 0.5 needs it)

`explore` logs in, prints a summary per character and writes the full game state to `state/`.
It sends only `Update`, nothing else.

## Commands

| Command | What it does | What it sends |
| --- | --- | --- |
| `explore` | Summary and full state in `state/` | only `Update` |
| `plan` | Next step of every module | only `Update` |
| `dungeon` | Next Legendary Dungeon move with the reason | only `Update` |
| `copy FROM TO...` | Gives TO the settings of FROM | nothing |
| `preset CHARACTER...` | Back to the preset of the class | nothing |
| `gui` | Local web GUI on http://127.0.0.1:8787 | nothing by itself, starts `run` or `explore` on click |
| `run` | Plays for real, refuses to start while `dry_run = true` | game actions |

`run` takes `--character ID`, `--max-actions N` and `--max-minutes M`. It logs to `logs/bot.log` and stops
on an unexpected effect or when mushrooms go down.

The rules are in `src/bot/`, one file per area. `is_allowed` in `src/bot/mod.rs` is the list of
commands that may be sent at all. Test everything offline with `cargo test`.

## GUI

`cargo run --release -- gui`, then open http://127.0.0.1:8787 on the Mac. From another computer
use a tunnel: `ssh -L 8787:127.0.0.1:8787 your-mac`, then open the same address there.
Only this Mac can reach the server. A running bot goes on when the GUI is closed.

## Characters and presets

`config.toml` holds what is the same for everyone: accounts, dry run, pauses, mushroom switches.
How a character plays is in `characters/<server>_<name>.toml`. The file name without `.toml` is the ID.
A new character gets the preset of its class on the first login, so nothing has to be set up by hand.

- Presets for all 13 classes are built in. Your own go to `presets/<Class>.toml` and apply to characters
  that are new from then on.
- `copy` works between classes, because settings say "main attribute", not "Strength".
- Mushroom switches are never copied.
- For more accounts add `more_accounts = ["second"]` and store each password in the keychain:
  `security add-generic-password -s sf-bot -a second -w`. One character plays at a time.
