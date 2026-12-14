#!/usr/bin/env bash
set -euo pipefail

APP_NAME="linclip"
APP_VER="$(sed -n 's/^version = "\([^"]*\)"/\1/p' Cargo.toml | head -n1)"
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

cargo build --release --locked
mkdir -p "$PKG_DIR/DEBIAN" "$PKG_DIR/usr/bin" "$PKG_DIR/usr/share/applications"
install -m 0755 target/release/linclip "$PKG_DIR/usr/bin/linclip"
cat > "$PKG_DIR/usr/share/applications/linclip.desktop" <<'DESKTOP'
[Desktop Entry]
Name=Linclip
Comment=Local clipboard history
Exec=linclip
Icon=edit-paste
Terminal=false
Type=Application
Categories=Utility;
DESKTOP
cat > "$PKG_DIR/DEBIAN/control" <<CONTROL
Package: ${APP_NAME}
Version: ${APP_VER}
Section: utils
Priority: optional
Architecture: ${ARCH}
Depends: libgtk-3-0 | libgtk-3-0t64
Maintainer: Linclip Local Build <noreply@localhost>
Description: Lightweight GTK clipboard history manager
CONTROL

dpkg-deb --build "$PKG_DIR" "$DEB_FILE"
echo "Built $DEB_FILE"
echo "Install with: sudo apt install ./$(basename "$DEB_FILE")"
