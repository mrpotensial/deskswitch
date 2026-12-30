# DeskSwitch

A compact, always-on-top virtual desktop switcher pill for Windows and [rustyfiles](https://github.com/gelenmedya/rustyfiles) add-on.

Designed for browser-based and mobile remote desktop sessions (Chrome Remote Desktop, RustDesk, AnyDesk, RDP) where local `Win+Tab` and `Win+Ctrl+Left/Right` shortcuts are locked or awkward to press.

## Features

- **Ultra-compact pill** (`‹` `[1]` `›`) with the active desktop number inside the stacked desktop icon.
- **One-click switching** via Previous / Next arrows, or click the center icon to jump to any desktop, create a new one, close the current one, rename it, or open Task View.
- **Right-click options menu**:
  - Rename current desktop (synced with Windows Explorer / Task View registry `Name` key)
  - Size (`Small` / `Medium` / `Large`)
  - Show desktop number (toggle)
  - Show prev/next arrows (toggle)
  - Orientation (`Horizontal` / `Vertical`)
  - Lock position (prevent accidental drags)
  - Start with Windows (off by default)
  - Start with rustyfiles (off by default; stays hidden until `rustyfiles.exe` is running)
  - Exit with rustyfiles (off by default)
  - Reset position / Quit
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

Output binary: `target\release\deskswitch.exe`.

## License

MIT
