# sf-bot

A bot for Shakes & Fidget with a window of its own. It knows all 13 classes, plays several
characters and accounts, and every feature can be switched and tuned per character.
Built on [sf-api](https://github.com/the-marenga/sf-api) (MIT).

> **Use at your own risk.** Bots most likely break the terms of the game, and **your account can be
> banned for good**. Do not use it with an account you care about. This project has nothing to do with
> Playa Games and comes without any warranty.

## Quick start

1. Download the file for your system from the Releases page. There is nothing to install.
2. Double-click it. The bot opens in its own window. If you close it while the bot plays, it asks whether to
   go on in the background.
   - The window needs the WebView2 Runtime on Windows, which Windows 10 and 11 normally have. Without it, or with
     `sf-bot --browser`, the same page opens in your browser.
   - Windows may warn about an unknown publisher: "More info", then "Run anyway".
     If the file vanishes right after the download, look into the protection history of Windows Security.
   - macOS: unpack the zip and run `xattr -dr com.apple.quarantine SF-Bot.app` in the terminal once.
   - Linux: `chmod +x` the file. Passwords need a Secret Service (GNOME Keyring, KWallet).
3. The first start leads you through it: account, characters, goal, gold reserve. More accounts are added
   under **Settings > Accounts**, where the setup can also be started again.
   - **S&F account**: one login with all its characters.
   - **Local account**: a character name that exists on one server only. Enter the server as it is in the
     address bar, for example `s1.sfgame.eu`.
   **Log in** checks name and password right away and says what is wrong. Only a login that works is
   stored. Your characters then load by themselves, with the preset of their class.
4. The overview says what would come first. Looking sends no game actions.
5. Start the bot there. **It plays for real from then on, until you stop it.** If nothing is
   due, it waits for the next timer and shows for what. With several characters you choose who takes turns.
   Limits for actions and minutes are optional, under **Settings**.

**Log out** stops the bot for this account and deletes the stored password, the settings stay.
**Remove account** also takes the account off the list.

Do not open the game in the browser while the bot plays, or they log each other out.

## What it does and does not do

Every area is on for a new character. The badge "experimental" only means that it did not run in the real
game yet, or only in part. One button switches everything on or off. Training and shop leave half of the
most gold of the day, change that with **gold reserve** on the training page.

The overview has a tile for each feature: its switch, what it does next, and a click opens the page with all
its settings and the state. The search on the left (Ctrl+K) finds every setting, also with typing errors.
The list of finished, partly finished and missing features is under **Feature list**.

- It never spends mushrooms unless you choose so. Tiger and dragon are for mushrooms: choose one on the page
  **Mount** and the bot rents it every 14 days, or the next one below if gold or mushrooms are not enough.
- For everything else the page **Mushrooms** has a number per day for each of 14
  actions, a budget per day and an amount that always stays. Everything is at zero at first, asks again, belongs
  to one character and is never copied or part of a preset. If more mushrooms go missing than planned, the bot stops.
- It never gambles, writes messages, joins guilds or changes your description.
- What may be sent at all is an allow list, `is_allowed` in `src/bot/mod.rs`.
- Passwords are in the keyring of your system (Windows Credential Manager, macOS Keychain, Secret
  Service), never in a file or log. With a single account the variable `SF_PASSWORD` works as a fallback.
- The GUI can be reached only from your own computer. It speaks English and German, the log file is always English.

## Files

Everything is in one folder of your user account, made on the first start:

| System | Folder |
| --- | --- |
| Windows | `%APPDATA%\sf-bot\data` |
| macOS | `~/Library/Application Support/sf-bot` |
| Linux | `~/.local/share/sf-bot` |

If the program does not start, a message shows the reason, and `logs/startup.log` in that folder has
more. The version is at the bottom of the menu, or run `sf-bot --version`.

A `config.toml` next to the program or in the current folder wins over that, and `SF_BOT_HOME` over both.

- `config.toml`: what is the same for all characters. Every value is explained in `config.example.toml`.
- `characters/<server>_<name>.toml`: how a character plays. The name without `.toml` is its ID.
- `presets/<Class>.toml`: your own presets, for characters that are new from then on.
- `state/`: the last state of each character. `logs/bot.log`: what the bot did.

The GUI can change every setting. The bot reads the files again before each decision, so changes work
without a restart.

### Notes on some settings

- **Goal** (`xp`, `gold`, `balanced`) decides about quests, expedition paths and rewards.
- **Training shares** are relative to the class, so settings can be copied between classes.
- **Dungeon pause** is a leveling tactic for patient players: no dungeons and no tower between two levels,
  then all of them at once. Dungeons give a fixed amount of XP, while the XP for a level rises until
  level 393 and quests give less and less after that, so saved dungeons are worth more later. It is off.
  Guides suggest to start at 360 to 390 and to end at 450 to 480
  ([2023](https://www.youtube.com/watch?v=y1wuW-2XgHU), [2024](https://www.youtube.com/watch?v=q2JDyfTUeoY)),
  and in [2025](https://www.youtube.com/watch?v=peUaO33wjao) some already ended it at about 460. The default is 370 to 470.
- **Late areas** (Hellevator, world boss, underworld, witch and others with the badge) are tested mostly with
  made-up game states. If the server refuses a step, the bot leaves it out for three hours
  and tries the next one. After two errors in a row the area pauses for 30 minutes.
- **Daily tasks** that need a fight without weapon or armor: the bot picks someone it beats without them, writes
  down what it takes off, fights and puts it back on. If the program ends in between, the next start does that first.
- **Sacrificing** in the arena manager resets it, so it is off until you switch it on yourself.

## Command line

Without a command the GUI starts.

| Command | What it does | What it sends |
| --- | --- | --- |
| `gui [--port N]` | GUI without opening the browser | nothing by itself |
| `password ACCOUNT` | Asks for a password and stores it. Local accounts are `name@server` | nothing |
| `check` | Tries the stored password of every account | one login each |
| `explore [ACCOUNT...]` | Summary and full state of every character | only `Update` |
| `plan` | Next step of every area | only `Update` |
| `dungeon` | Next Legendary Dungeon move with the reason | only `Update` |
| `copy FROM TO...` | Gives TO the settings of FROM | nothing |
| `preset CHARACTER...` | Back to the preset of the class | nothing |
| `run` | Plays for real | game actions |
| `daemon [CHARACTER...]` | Plays the named characters, or all with `autoplay`, until stopped | game actions |

`run` takes `--character ID`, `--max-actions N`, `--max-minutes M`, and `--only AREA` with `--once` for a
single step.

### Daemon

`daemon` is also what **Start bot** in the GUI runs. It logs in once per account and plays
all characters at the same time, each in its own session. `parallel = false` plays them one after the other,
`max_parallel` sets a limit. The bot visits a character and leaves until something is due, at least 5 minutes and at most `daemon_check_minutes`. It takes
`--max-actions N` and `--max-minutes M` too. It steps back on server errors or if someone else is logged in, and tries again after
15, 30, 60, 120 and then every 240 minutes (every 15 without internet, at most 60 apart if the server is down).
After a wrong password 3 times in a row, or if mushrooms go missing, that
character stays off until the next start. The others go on. Only one character per server looks up players for
the scrapbook, and its limit per hour counts for the whole server.

Each character (`autoplay`) and each account (`paused_accounts` in `config.toml`) has a switch on the overview.
They work while the bot runs and stay as they are after a restart, except for accounts when auto login is used
(see below). A pause lets the step under way finish.

If a character goes round in circles, the bot logs it in again once and pauses it if that does not help (`watchdog`,
`watchdog_minutes`, `watchdog_repeats`). **↻** on the overview logs in again by hand.

### Playing without a click

Both are off until you switch them on under **Settings > Accounts > Play by itself**:

- **Start with the computer** opens the program after you log in to your computer, without a window. The icon
  next to the clock brings it up; on Linux it is minimized instead. The copy of the program you opened last is the one that starts.
- **Auto login**, one switch per account (`auto_accounts` in `config.toml`): the account logs in with its stored
  password and plays as soon as the program starts, also when you open it yourself. Accounts without it are paused
  then, and one with it plays even if you had paused it before.

While the bot runs, no connection, server trouble or another login never switch an account off, with or without auto
login. The bot logs in again with the stored password: every 15 minutes without internet, after at most an hour if the
server is down, otherwise after at most 4 hours. A wrong password switches it off after 3 tries, and missing
mushrooms do at once.

How this works on each system, and how to run only the daemon instead, is in [autostart](autostart/README.md).

### Updates

The GUI asks GitHub every few hours for a newer release (`update_check = false` turns that off) and shows its notes.
Only after a click it loads the file for your system, compares it with `SHA256SUMS.txt` of the release, tries if it
starts, and puts it in the place of the program. The old one stays next to it with `.old` in its name. After a
restart the bot goes on if it was playing.

## Development

`cargo test` works offline. `rust-toolchain.toml` picks nightly, which sf-api 0.5 needs. The rules are in
`src/bot/`, one file per area. `./build-exe.sh` builds the Windows program on a Mac. A tag like `v0.1.0`
builds all systems on GitHub (`.github/workflows/release.yml`).

Want to help? See [CONTRIBUTING.md](CONTRIBUTING.md). Found a security problem? See [SECURITY.md](SECURITY.md).

## License

MIT, see [LICENSE](LICENSE). What it is built on: [THIRD_PARTY.md](THIRD_PARTY.md).

Shakes & Fidget is a game and a trademark of Playa Games GmbH. This project is not made, supported or approved by
them and contains no artwork or other files of the game.
