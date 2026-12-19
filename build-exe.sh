#!/bin/sh
# Builds dist/sf-bot.exe on a Mac. Needs: brew install mingw-w64 nasm
# and: rustup target add x86_64-pc-windows-gnu
set -eu
cd "$(dirname "$0")"
# Keeps the folder names of this computer out of the program.
export RUSTFLAGS="--remap-path-prefix=$HOME=home"
cargo build --release --locked --target x86_64-pc-windows-gnu
mkdir -p dist
cp target/x86_64-pc-windows-gnu/release/sf-bot.exe dist/
ls -lh dist/sf-bot.exe
