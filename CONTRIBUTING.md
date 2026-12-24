# Contributing

Issues and pull requests are welcome.

## Before you open a pull request

```
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo clippy --locked --no-default-features -- -D warnings
cargo test --locked
```

`rust-toolchain.toml` picks the right toolchain. On Linux the window needs
`libwebkit2gtk-4.1-dev` and `libgtk-3-dev`.

## Rules of the bot

- What may be sent to the game is the allow list `is_allowed` in `src/bot/mod.rs`. Every new command needs an
  entry there and a test.
- Nothing spends mushrooms except through the budget in `src/mushrooms.rs`, which is at zero by default.
- No messages, no gambling, no joining or leaving of guilds.
- If the server answers something unexpected, stop and log it. Do not guess.
- Every setting has a control on the page, a short help text, a checked range and both languages
  (`src/gui/lang.js`). A test fails if a control is missing.
- Commands have random pauses of at least three seconds between them. Points of training in a row have none, that is
  like holding the button in the game.

## Test data

Never commit real names, player ids, servers, states or logs. Everything in `testdata/` is made anonymous.
