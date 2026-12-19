#!/bin/sh
# Builds dist/sf-bot.exe and dist/sf-bot-mac on a Mac. Needs: brew install mingw-w64 nasm
# and: rustup target add x86_64-pc-windows-gnu
set -eu
cd "$(dirname "$0")"
# Keeps the folder names of this computer out of the program.
export RUSTFLAGS="--remap-path-prefix=$HOME=home"
win=x86_64-pc-windows-gnu
mac="$(uname -m | sed s/arm64/aarch64/)-apple-darwin"
cargo build --release --locked --target "$win"
# The one that uses the browser, in case the window does not work somewhere.
cargo build --release --locked --target "$win" --no-default-features --target-dir target/browser
cargo build --release --locked --target "$mac"
mkdir -p dist
# Copy first and then rename, so a download never finds half a file or none.
put() {
  cp "$1" "dist/.$2.new"
  mv -f "dist/.$2.new" "dist/$2"
}
put "target/$win/release/sf-bot.exe" sf-bot-fenster.exe
put "target/browser/$win/release/sf-bot.exe" sf-bot.exe
put "target/$mac/release/sf-bot" sf-bot-mac
./bundle-mac.sh "target/$mac/release/sf-bot" dist
cat > dist/README.txt <<'TXT'
sf-bot-fenster.exe   Windows, with a window of its own. Double-click it.
sf-bot.exe           Windows, the same in your browser. Take it if the window does not work.
SF-Bot.app           macOS, with a window of its own. Double-click it.
sf-bot-mac           macOS, the same for the terminal.

sf-bot-fenster.exe   Windows, mit eigenem Fenster. Doppelklicken.
sf-bot.exe           Windows, dasselbe im Browser. Nimm es, wenn das Fenster nicht klappt.
SF-Bot.app           macOS, mit eigenem Fenster. Doppelklicken.
sf-bot-mac           macOS, dasselbe fuer das Terminal.
TXT
ls -lh dist
