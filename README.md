# DeskSwitch

A compact, always-on-top virtual desktop switcher pill for Windows and [rustyfiles](https://github.com/gelenmedya/rustyfiles) add-on.

Designed for browser-based and mobile remote desktop sessions (Chrome Remote Desktop, RustDesk, AnyDesk, RDP) where local `Win+Tab` and `Win+Ctrl+Left/Right` shortcuts are locked or awkward to press.

## Features

- **Ultra-compact anti-aliased pill** (`‹` `[1]` `›`) rendered with GDI+ layered windows (`WS_EX_LAYERED` + `UpdateLayeredWindow`) — smooth rounded edges, subtle drop shadow, pointing hand cursors, and the active desktop number inside the stacked desktop icon.
- **Custom desktop switcher popup** (click the center icon):
  - Previous / Next buttons (`‹` / `›`) with current desktop title (`Desktop X (X/Y)`)
  - Click any row to jump directly to that desktop
  - **Rename pencil icon** beside the close (`×`) button on the active row (custom rounded GDI+ dialog synced with Windows Explorer / Task View's `Name` registry key)
  - **`+ New desktop`** and **`Task View`** buttons
  - Automatically closes when clicking outside or pressing `Esc`
- **Custom right-click options menu**:
  - **Size slider** (`75%` – `160%`, live preview)
  - **Opacity slider** (`20%` – `100%`, live preview)
  - **Show background** (hide card background & shadow to keep only icons and arrows floating)
  - **Always on top** (keeps the pill above other topmost windows like the taskbar/Dock)
  - **Disable animations** (turns off Windows' virtual desktop slide & window animations immediately via `SPI_SETANIMATION` + `SPI_SETCLIENTAREAANIMATION`)
  - **Center opens Task View** (off by default; opens `Win+Tab` directly when clicking the center icon instead of the popup)
  - **Show desktop number** (toggle)
  - **Show prev/next arrows** (toggle)
  - **Vertical layout** (`Horizontal` / `Vertical`)
  - **Lock position** (prevent accidental drags)
  - **Start with Windows** (off by default)
  - **Start with rustyfiles** (off by default; stays hidden until `rustyfiles.exe` is running)
  - **Exit with rustyfiles** (off by default)
  - **Reset position** / **Quit**
- **Exact position memory**: clamps using the pill's visible bounds across multi-monitor virtual screens so placing it centered on the bottom taskbar persists accurately after restart.
- **Always visible in Remote Desktop**: never sets `WDA_EXCLUDEFROMCAPTURE`.
- **Follows rustyfiles' `look.json`**: automatically matches theme (`light` / `dark` / `black`), accent, colors, and font.
- **Zero network activity**.
- **Clean uninstall**: `deskswitch.exe --uninstall` removes the `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\DeskSwitch` entry.

## Settings location

Stored in `%APPDATA%\deskswitch\settings.json`.

## Building

```powershell
cargo test
cargo build --release
```

Output binary: `target\release\deskswitch.exe` (~286 KB).

## License

MIT
