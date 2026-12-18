#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_DIR="$(cd "${SCRIPT_DIR}/.." && pwd)"
BUILD_DIR="${PROJECT_DIR}/build"
APP_BUNDLE="${BUILD_DIR}/Mac Explorer.app"
INSTALLERS_DIR="${BUILD_DIR}/installers"
PKG_OUTPUT="${INSTALLERS_DIR}/Mac Explorer Installer.pkg"
SETUP_OUTPUT="${INSTALLERS_DIR}/mac-explorer-setup"

if [[ ! -d "${APP_BUNDLE}" ]]; then
    echo "App bundle not found at ${APP_BUNDLE}; packaging first..."
    "${PROJECT_DIR}/package_app.sh"
fi

mkdir -p "${INSTALLERS_DIR}"

WORK_DIR="$(mktemp -d "${TMPDIR:-/tmp}/mac-explorer-installer.XXXXXX")"
cleanup() {
    rm -rf "${WORK_DIR}"
}
trap cleanup EXIT

STAGE_ROOT="${WORK_DIR}/stage"
RESOURCES_DIR="${WORK_DIR}/resources"
COMPONENT_PLIST="${WORK_DIR}/component.plist"
COMPONENT_PKG="${WORK_DIR}/MacExplorerComponent.pkg"

mkdir -p "${STAGE_ROOT}" "${RESOURCES_DIR}"
ditto "${APP_BUNDLE}" "${STAGE_ROOT}/Mac Explorer.app"

# Generate component plist and disable bundle relocation
pkgbuild --analyze --root "${STAGE_ROOT}" "${COMPONENT_PLIST}" >/dev/null
/usr/libexec/PlistBuddy -c "Set :0:BundleIsRelocatable false" "${COMPONENT_PLIST}"

# Build component package targeting /Applications (supports both localSystem and currentUserHome domains)
pkgbuild \
    --root "${STAGE_ROOT}" \
    --component-plist "${COMPONENT_PLIST}" \
    --identifier "com.macostools.MacExplorer.pkg" \
    --version "0.1.0" \
    --install-location "/Applications" \
    "${COMPONENT_PKG}"

cp -f "${SCRIPT_DIR}/welcome.html" "${RESOURCES_DIR}/welcome.html"
cp -f "${SCRIPT_DIR}/readme.html" "${RESOURCES_DIR}/readme.html"

ARCH="$(uname -m)"
DIST_XML="${WORK_DIR}/distribution.xml"
sed "s/hostArchitectures=\"[^\"]*\"/hostArchitectures=\"${ARCH}\"/" "${SCRIPT_DIR}/distribution.xml" > "${DIST_XML}"

rm -f "${PKG_OUTPUT}"
productbuild \
    --distribution "${DIST_XML}" \
    --resources "${RESOURCES_DIR}" \
    --package-path "${WORK_DIR}" \
    "${PKG_OUTPUT}"

echo "Built native installer package: ${PKG_OUTPUT}"

# Build standalone self-extracting Swift setup/uninstaller binary
TAR_PATH="${WORK_DIR}/MacExplorer.app.tar.gz"
PAYLOAD_SWIFT="${WORK_DIR}/PayloadData.swift"
COPYFILE_DISABLE=1 tar -C "${BUILD_DIR}" -czf "${TAR_PATH}" "Mac Explorer.app"

{
    echo 'let embeddedAppTarGzBase64 = """'
    /usr/bin/base64 -b 76 -i "${TAR_PATH}"
    echo '"""'
} > "${PAYLOAD_SWIFT}"

swiftc \
    -O \
    -parse-as-library \
    -target "${ARCH}-apple-macosx14.0" \
    -framework AppKit \
    -framework Foundation \
    "${SCRIPT_DIR}/SetupMain.swift" \
    "${PAYLOAD_SWIFT}" \
    -o "${SETUP_OUTPUT}"

chmod 755 "${SETUP_OUTPUT}"
codesign --force --sign - "${SETUP_OUTPUT}"
codesign --verify "${SETUP_OUTPUT}"

echo "Built standalone setup binary: ${SETUP_OUTPUT}"
