#!/bin/sh
# Prints what is new in a version: release-notes.sh vX.Y.Z
# Fails if that is not the version of the program or has no notes.
set -eu
cd "$(dirname "$0")"
version="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)"
if [ "$1" != "v$version" ]; then
  echo "the tag is $1, but Cargo.toml says $version" >&2
  exit 1
fi
notes="$(tr -d '\r' < CHANGELOG.md | awk -v v="$version" '/^## /{on = ($2 == v); next} on')"
if [ -z "$notes" ]; then
  echo "CHANGELOG.md says nothing about $version" >&2
  exit 1
fi
printf '%s\n' "$notes"
