#!/bin/sh
# Builds dist/sf-bot.exe and dist/sf-bot-mac on a Mac. Needs: brew install mingw-w64 nasm
# and: rustup target add x86_64-pc-windows-gnu
set -eu
cd "$(dirname "$0")"
# Keeps the folder names of this computer out of the program.
export RUSTFLAGS="--remap-path-prefix=$HOME=home"
cargo build --release --locked --target x86_64-pc-windows-gnu
mac="$(uname -m | sed s/arm64/aarch64/)-apple-darwin"
cargo build --release --locked --target "$mac"
mkdir -p dist
# Copy first and then rename, so a download never finds half a file or none.
put() {
  cp "$1" "dist/.$2.new"
  mv -f "dist/.$2.new" "dist/$2"
}
put target/x86_64-pc-windows-gnu/release/sf-bot.exe sf-bot.exe
put "target/$mac/release/sf-bot" sf-bot-mac
cat > dist/README.txt <<'TXT'
sf-bot.exe   Windows. Double-click it. It does not run on a Mac.
sf-bot-mac   macOS. Double-click it. A terminal window opens, keep it open.

sf-bot.exe   Windows. Doppelklicken. Laeuft nicht auf dem Mac.
sf-bot-mac   macOS. Doppelklicken. Ein Terminal-Fenster geht auf, lass es offen.
TXT
ls -lh dist
