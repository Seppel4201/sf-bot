#!/bin/sh
# Makes SF-Bot.app: bundle-mac.sh PROGRAM FOLDER
set -eu
cd "$(dirname "$0")"
app="$2/SF-Bot.app"
new="$2/.SF-Bot.app.new"
rm -rf "$new"
mkdir -p "$new/Contents/MacOS" "$new/Contents/Resources"
cp "$1" "$new/Contents/MacOS/sf-bot"
icons="$(mktemp -d)/icon.iconset"
mkdir "$icons"
for n in 16 32 128 256 512; do
  sips -z $n $n assets/icon.png --out "$icons/icon_${n}x$n.png" >/dev/null
  sips -z $((n * 2)) $((n * 2)) assets/icon.png --out "$icons/icon_${n}x$n@2x.png" >/dev/null
done
iconutil -c icns "$icons" -o "$new/Contents/Resources/icon.icns"
version="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)"
cat > "$new/Contents/Info.plist" <<XML
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleName</key><string>SF-Bot</string>
<key>CFBundleIdentifier</key><string>sf-bot</string>
<key>CFBundleExecutable</key><string>sf-bot</string>
<key>CFBundleIconFile</key><string>icon</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>$version</string>
<key>NSHighResolutionCapable</key><true/>
</dict></plist>
XML
codesign --force --sign - "$new" 2>/dev/null
rm -rf "$app"
mv "$new" "$app"
