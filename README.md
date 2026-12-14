# MintClip

MintClip is a small GTK3 clipboard history manager for Linux. It keeps recent text and image clips in a local SQLite database, with search, pinning, and keyboard navigation. History is stored under `${XDG_DATA_HOME:-~/.local/share}/mintclip-rs/` and configuration under `${XDG_CONFIG_HOME:-~/.config}/mintclip-rs/`.

## Build and install

Build dependencies: Rust/Cargo, GTK3 development headers, `pkg-config`, and `dpkg-dev`.

```sh
./install.sh
sudo apt install ./mintclip-rs_0.6.3_*.deb
```

The script does not install toolchains or update system packages. It writes a Debian package into the project directory. Remove it with `sudo apt remove mintclip-rs`.

Launch **MintClip** from the Mint menu, or bind `mintclip-rs` to a shortcut in Keyboard → Shortcuts. Bind `Super+V` if you want it to behave like a clipboard picker. Press Up/Down to navigate, Enter to copy the selected item, and Escape to close. The window captures while open. Enable **Keep running after closing the window** to keep the history watcher alive in the background. This consumes some memory and reads the current clipboard while enabled.

In **Settings → Appearance**, choose **System**, **Day**, or **Night**. System is the default and follows the active GTK desktop theme, including theme changes while MintClip is open.

The compact history window is sized as a clipboard flyout. Click a clip to copy it; the horizontal icon row provides pin, send-to-phone, and delete actions. Image previews are scaled to fit the card without being cropped.

Auto-paste is optional and requires `xdotool` on X11 or `wtype` on Wayland. Without those utilities, selecting a clip only places it on the clipboard.

## Images

Images are saved as PNG files in the app data directory. They are included in history only when image capture is enabled. Use **Clear unpinned** to remove unpinned history; pinned clips stay until individually unpinned or deleted.

## Gboard Web Clipboard

Jason Wu's patch provides a phone-hosted web portal for browser-to-phone and phone-to-browser clipboard transfer over the same LAN, with a pairing code. The phone's portal is the supported user interface for pairing and transferring clips. Keep it open in a browser and pair there. When phone content is copied to the desktop clipboard through that page, MintClip can capture it while its window or background watcher is active.

MintClip also includes an experimental configurable HTTP bridge. The patch's public feature description does not specify a stable desktop API contract, so endpoint paths and request/response fields may differ by patch version. The **Pair experimental API bridge** control uses the paths and JSON field names in `config.json`; inspect and configure these to match your installed patch before enabling it. `--probe URL` checks only that the portal responds; it does not discover API routes. The in-memory pairing session is lost when MintClip exits, so pair again after relaunching. Do not expose the phone portal beyond a trusted local network, and do not use untrusted HTTP endpoints.

The HTTP bridge is off by default. To use the official portal without the bridge, leave pairing disabled and use the browser portal with MintClip's normal clipboard capture.
