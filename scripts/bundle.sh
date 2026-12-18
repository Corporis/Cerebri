#!/bin/sh
# Assembles build/Cerebri.app: the app, and beside it the command line that
# agents start. Signed with the local "Cerebri Local Signing" certificate when
# the keychain has one, else ad hoc.
set -eu
cd "$(dirname "$0")/.."
(cd web && { [ -d node_modules ] || npm ci; } && npm run build)
cargo build --release -p cerebri-app -p cerebri-server
app=build/Cerebri.app
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp target/release/cerebri-app target/release/cerebri "$app/Contents/MacOS/"
# The icon on the plate the other Corporis apps have (Icon Composer), so that
# macOS 26 and later do not put it on a grey one of their own.
xcrun actool app/icons/AppIcon.icon --compile "$app/Contents/Resources" \
  --platform macosx --minimum-deployment-target 13.0 --app-icon AppIcon \
  --output-partial-info-plist build/icon.plist >/dev/null
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleName</key><string>Cerebri</string>
  <key>CFBundleDisplayName</key><string>Cerebri</string>
  <key>CFBundleIdentifier</key><string>dev.corporis.cerebri</string>
  <key>CFBundleExecutable</key><string>cerebri-app</string>
  <key>CFBundleIconFile</key><string>AppIcon</string>
  <key>CFBundleIconName</key><string>AppIcon</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>LSMinimumSystemVersion</key><string>13.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSAppTransportSecurity</key><dict><key>NSAllowsLocalNetworking</key><true/></dict>
</dict></plist>
PLIST
identity=$(security find-identity -p codesigning | awk '/"Cerebri Local Signing"/ { print $2; exit }')
codesign --force --sign "${identity:--}" "$app/Contents/MacOS/cerebri"
codesign --force --sign "${identity:--}" "$app"
echo "$app"
