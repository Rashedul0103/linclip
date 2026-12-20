# Linclip

Linclip is a small GTK3 clipboard history manager for Linux. It keeps recent text and image clips in a local SQLite database, with search, pinning, and keyboard navigation. History is stored under `${XDG_DATA_HOME:-~/.local/share}/linclip/` and configuration under `${XDG_CONFIG_HOME:-~/.config}/linclip/`.

## Build and install

Build dependencies: Rust/Cargo, GTK3 development headers (`libgtk-3-dev`), `build-essential`, `pkg-config`, and `dpkg-dev`.

```sh
./install.sh
sudo apt install ./linclip_*.deb
```

The script does not install toolchains or update system packages. It writes a Debian package into the project directory. Remove it with `sudo apt remove linclip`.

## Automated releases

Every push to `main` (or `master`) automatically runs `.github/workflows/release.yml`:

1. Increments the patch version in `Cargo.toml` (skipping any tag that already exists).
2. Builds the release binary and `.deb` package with `./install.sh`.
3. Commits the bumped version and pushes the `vX.Y.Z` tag (marked `[skip ci]` to avoid loops).
4. Publishes the built `linclip_<version>_<arch>.deb` asset under **GitHub Releases**.

Make sure **Settings → Actions → General → Workflow permissions** is set to **Read and write permissions** on the GitHub repository so the workflow can push the version commit, tag, and release.

## Usage

Launch **Linclip** from the application menu, or bind `linclip` to a shortcut in Keyboard → Shortcuts (such as `Super+V`). Press Up/Down to navigate, Enter to copy the selected item, `Alt+1`–`9` for quick copy, `Shift+Delete` to remove, and Escape to close. Enable **Keep running in background** to keep the history watcher alive in the tray.

In **Settings → Appearance**, choose **System**, **Day**, or **Night**. System is the default and follows the active GTK desktop theme, including theme changes while Linclip is open.

The compact history window is sized as a clipboard flyout. Click a clip to copy it; row icons provide pin, send-to-phone, and delete actions. Image previews are scaled to fit the card without being cropped.

Auto-paste is optional and requires `xdotool` on X11 or `wtype` on Wayland. Without those utilities, selecting a clip only places it on the clipboard.

## Images

Images are saved as PNG files in the app data directory. They are included in history only when image capture is enabled. Use **Clear unpinned** to remove unpinned history; pinned clips stay until individually unpinned or deleted.

## Gboard Web Clipboard

Jason Wu's patch provides a phone-hosted web portal for browser-to-phone and phone-to-browser clipboard transfer over the same LAN, with a pairing code. The phone's portal is the supported user interface for pairing and transferring clips. Keep it open in a browser and pair there. When phone content is copied to the desktop clipboard through that page, Linclip can capture it while its window or background watcher is active.

Linclip also includes an experimental configurable HTTP bridge. The patch's public feature description does not specify a stable desktop API contract, so endpoint paths and request/response fields may differ by patch version. The **Pair bridge** control uses the paths and JSON field names in `config.json`; inspect and configure these to match your installed patch before enabling it. `--probe URL` checks only that the portal responds; it does not discover API routes. Do not expose the phone portal beyond a trusted local network, and do not use untrusted HTTP endpoints.
