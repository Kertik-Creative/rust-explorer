#!/usr/bin/env bash
set -euo pipefail
DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "${DIR}"
swift build -c release
BIN="${DIR}/.build/release/MacExplorer"
APP="${DIR}/build/Mac Explorer.app"
rm -rf "${APP}"
mkdir -p "${APP}/Contents/MacOS" "${APP}/Contents/Resources"
cp "${BIN}" "${APP}/Contents/MacOS/MacExplorer"
chmod +x "${APP}/Contents/MacOS/MacExplorer"
cp "${DIR}/Resources/AppIcon.icns" "${APP}/Contents/Resources/AppIcon.icns"
cat > "${APP}/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleDevelopmentRegion</key>
    <string>en</string>
    <key>CFBundleExecutable</key>
    <string>MacExplorer</string>
    <key>CFBundleIdentifier</key>
    <string>com.macostools.MacExplorer</string>
    <key>CFBundleInfoDictionaryVersion</key>
    <string>6.0</string>
    <key>CFBundleName</key>
    <string>Mac Explorer</string>
    <key>CFBundleDisplayName</key>
    <string>Mac Explorer</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleShortVersionString</key>
    <string>0.3.0</string>
    <key>CFBundleVersion</key>
    <string>3</string>
    <key>LSMinimumSystemVersion</key>
    <string>14.0</string>
    <key>NSHighResolutionCapable</key>
    <true/>
    <key>NSSupportsAutomaticGraphicsSwitching</key>
    <true/>
    <key>CFBundleIconFile</key>
    <string>AppIcon</string>

</dict>
</plist>
PLIST
codesign --force --deep --sign - "${APP}"
codesign --verify --deep --strict "${APP}"
echo "Packaged: ${APP}"
