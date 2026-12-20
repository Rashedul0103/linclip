#!/usr/bin/env bash
set -euo pipefail

APP_NAME="linclip"
APP_VER="$(sed -n 's/^version = "\([^"]*\)"/\1/p' Cargo.toml | head -n1)"
if [[ -z "$APP_VER" ]]; then
  echo "Could not read version from Cargo.toml." >&2
  exit 1
fi

ARCH="$(dpkg --print-architecture)"
PKG_DIR="$(mktemp -d "/tmp/${APP_NAME}.XXXXXX")"
DEB_FILE="./${APP_NAME}_${APP_VER}_${ARCH}.deb"
cleanup() { rm -rf "$PKG_DIR"; }
trap cleanup EXIT

if ! command -v cargo >/dev/null 2>&1; then
  echo "Rust/Cargo is required. Install Rust from https://rustup.rs, then rerun this script." >&2
  exit 1
fi
for tool in pkg-config dpkg-deb; do
  if ! command -v "$tool" >/dev/null 2>&1; then
    echo "Missing required build tool: $tool" >&2
    exit 1
  fi
done
if ! pkg-config --exists gtk+-3.0; then
  echo "Missing GTK3 development files. Install libgtk-3-dev, then rerun." >&2
  exit 1
fi

export LINCLIP_RELEASE_DATE="${LINCLIP_RELEASE_DATE:-$(date -u +%Y-%m-%d)}"

if [[ -f Cargo.lock ]]; then
  cargo build --release --locked
else
  cargo build --release
fi

mkdir -p \
  "$PKG_DIR/DEBIAN" \
  "$PKG_DIR/usr/bin" \
  "$PKG_DIR/usr/share/applications" \
  "$PKG_DIR/usr/share/icons/hicolor/128x128/apps" \
  "$PKG_DIR/usr/share/pixmaps"

chmod 0755 "$PKG_DIR/DEBIAN"
install -m 0755 "target/release/${APP_NAME}" "$PKG_DIR/usr/bin/${APP_NAME}"

if [[ -f icon.png ]]; then
  install -m 0644 icon.png "$PKG_DIR/usr/share/icons/hicolor/128x128/apps/${APP_NAME}.png"
  install -m 0644 icon.png "$PKG_DIR/usr/share/pixmaps/${APP_NAME}.png"
fi

cat > "$PKG_DIR/usr/share/applications/${APP_NAME}.desktop" <<DESKTOP
[Desktop Entry]
Name=Linclip
Comment=Local-first GTK3 clipboard history manager
Exec=${APP_NAME}
Icon=${APP_NAME}
Terminal=false
Type=Application
Categories=Utility;
StartupNotify=false
DESKTOP
chmod 0644 "$PKG_DIR/usr/share/applications/${APP_NAME}.desktop"

INSTALLED_SIZE="$(du -sk "$PKG_DIR/usr" | awk '{print $1}')"

cat > "$PKG_DIR/DEBIAN/control" <<CONTROL
Package: ${APP_NAME}
Version: ${APP_VER}
Section: utils
Priority: optional
Architecture: ${ARCH}
Installed-Size: ${INSTALLED_SIZE}
Depends: libgtk-3-0 | libgtk-3-0t64
Recommends: xdotool, wtype
Maintainer: Linclip Maintainers <rashedulislam0103@gmail.com>
Description: Local-first GTK3 clipboard manager for Linux
 Lightweight clipboard history manager with text, image, system tray,
 search, pinning, keyboard navigation, and optional Gboard Web Clipboard
 bridge support.
CONTROL
chmod 0644 "$PKG_DIR/DEBIAN/control"

dpkg-deb --root-owner-group --build "$PKG_DIR" "$DEB_FILE"
echo "Built $DEB_FILE"
echo "Install with: sudo apt install ./$(basename "$DEB_FILE")"
