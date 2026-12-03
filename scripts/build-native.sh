#!/bin/bash
# Builds the native app (apps/native) into apps/native/dist/Aperto.app and signs it with the same
# local development identity as the Electron app. It installs nothing.
set -euo pipefail
cd "$(dirname "$0")/.."

if [[ "$(uname -s)" != Darwin || "$(uname -m)" != arm64 ]]; then
    echo 'The local app build requires an Apple Silicon Mac.' >&2
    exit 1
fi

cargo build --release -p aperto
version="$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)"
app=apps/native/dist/Aperto.app
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp target/release/aperto "$app/Contents/MacOS/Aperto"
# The bundle identifier is the Electron app's: sign.py signs only Aperto, and macOS keeps
# notification permission and the aperto:// links with the app, not the build. F95zone's
# "Open in F95zone Library" buttons open f95zone-library:// links, which Aperto answers because
# the official app has no macOS build.
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>Aperto</string>
  <key>CFBundleDisplayName</key><string>Aperto</string>
  <key>CFBundleIdentifier</key><string>com.aperto.desktop</string>
  <key>CFBundleExecutable</key><string>Aperto</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
  <key>CFBundleDevelopmentRegion</key><string>en</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>CFBundleIconFile</key><string>Aperto</string>
  <key>CFBundleIconName</key><string>Aperto</string>
  <key>CFBundleURLTypes</key>
  <array>
    <dict>
      <key>CFBundleURLName</key><string>Aperto link</string>
      <key>CFBundleURLSchemes</key><array><string>aperto</string></array>
    </dict>
    <dict>
      <key>CFBundleURLName</key><string>F95zone Library link</string>
      <key>CFBundleURLSchemes</key><array><string>f95zone-library</string></array>
    </dict>
  </array>
  <key>LSMinimumSystemVersion</key><string>14.0</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.productivity</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSSupportsAutomaticGraphicsSwitching</key><true/>
</dict>
</plist>
PLIST
plutil -lint -s "$app/Contents/Info.plist"
# The Icon Composer artwork, compiled so macOS renders the layered Liquid Glass icon
# (Aperto.icns stays as the fallback for older systems).
staging="$(mktemp -d)"
trap 'rm -rf "$staging"' EXIT
xcrun actool Artwork/Aperto.icon \
    --compile "$app/Contents/Resources" \
    --output-format human-readable-text --notices --warnings --errors \
    --output-partial-info-plist "$staging/icon-info.plist" \
    --app-icon Aperto --include-all-app-icons \
    --enable-on-demand-resources NO --development-region en \
    --target-device mac --minimum-deployment-target 14.0 --platform macosx
python3 scripts/sign.py "$app"
printf 'Built and signed %s\n' "$PWD/$app"
