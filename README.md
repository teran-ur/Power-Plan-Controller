# Power Plan Controller

Lightweight native Windows desktop utility for discovering installed Windows power plans, displaying the currently active plan, and switching between plans quickly from the system tray.

Target platform: Windows 10 and Windows 11 (x64).

## Features

- **Tray-first switching:** Right-click the notification-area icon and click any discovered power plan (no more than two clicks). Active plan is marked with a checkmark and shown in the hover tooltip.
- **Dynamic application icons:** Multi-resolution `.ico` family (`16×16`, `32×32`, `48×48`, `256×256`) switches dynamically across the system tray, main window title bar, and running taskbar icon to match the confirmed active plan:
  - **Balanced** — steel-blue centered gauge dial
  - **Power Saver** — emerald-green battery
  - **High Performance** — amber-orange lightning bolt
  - **Ultimate Performance** — deep crimson double chevrons
  - **Custom / Unknown** — slate-graphite default power symbol
  - **Custom per-plan overrides:** Use **Change Icon...** / **Reset Icon** in the main window to assign any `.ico` or `.png` file to the active plan (copied into `<config_dir>\icons\<guid>.ico`).
- **Compact native Win32 main window:** Traditional understated Windows layout with Common Controls v6, Per-Monitor V2 DPI scaling, keyboard navigation (`Tab`, `Arrow`, `Space`, `Enter`), active plan display, radio list of all plans, **Change Icon... / Reset Icon**, a one-click **Power Options (Control Panel)** button, preferences, **Refresh**, **Minimise to tray**, and **Exit**.
- **External change detection:** Event-driven Win32 `RegisterPowerSettingNotification` (`GUID_POWERSCHEME_PERSONALITY`) paired with a conservative 15-second in-process `PowerGetActiveScheme` fallback (spawns zero `powercfg.exe` processes while idle).
- **Safe power-plan control:** Validates and normalizes GUIDs, checks plan membership before switching, invokes `powercfg.exe` with explicit arguments (`CREATE_NO_WINDOW`, no shell), and confirms the active scheme before updating any UI surface.
- **Versioned preferences:** Small JSON config at `%APPDATA%\PowerPlanController\settings.json` with safe fallback defaults for missing, malformed, or unsupported versions. Optional per-user **Start with Windows** (`HKCU\Software\Microsoft\Windows\CurrentVersion\Run\PowerPlanController`).
- **No admin required:** Embedded manifest specifies `asInvoker`.

## Implementation Status

| Phase | Area | Status |
|---|---|---|
| Phase 1 | Project foundation (`Cargo.toml`, `rustfmt.toml`, `.gitignore`) | Implemented & verified on Windows 11 x64 |
| Phase 2 | Power plan discovery (`src/power/model.rs`, `parser.rs`, `detector.rs`) | Implemented & verified (unit tests + live `powercfg`) |
| Phase 3 | Power plan switching (`src/power/controller.rs`, `--switch <GUID>`) | Implemented & verified (unit tests + live switch/restore) |
| Phase 4 | System tray integration (`src/tray/mod.rs`, `menu.rs`) | Implemented & verified (build, startup, single-instance); interactive taskbar clicks need manual visual check |
| Phase 5 | Dynamic icon system (`assets/icons/*.ico`, `build.rs`, `src/windows/icons.rs`) | Implemented & verified (`.ico` checks, static exe icon/metadata, `WM_SETICON`/`WM_GETICON`) |
| Phase 6 | Native Win32 main window (`src/ui/main_window.rs`) | Implemented & verified (build, DPI scaling, dynamic `WM_GETICON` update test); visual appearance needs manual check |
| Phase 7 | External change detection (`src/windows/notifications.rs`) | Implemented & verified (native `PowerGetActiveScheme` match + notification registration test); external Settings switch needs manual check |
| Phase 8 | Versioned JSON config & startup (`src/config/settings.rs`, `src/windows/startup.rs`) | Implemented & verified (unit tests + quoting + read-only startup check) |
| Phase 9 | QA, release build, docs & installer script (`installer/power-plan-controller.iss`) | Release build & QA complete; Inno Setup script not compiled (`ISCC.exe` not installed) |

## Usage

- `PowerPlanController.exe` — Launches the utility (single-instance). On the very first launch (before `settings.json` exists), the main window opens visibly while **Start minimised to tray** is ticked and saved so subsequent launches start minimised to the tray unless you untick it. Left-click the tray icon or choose **Open** from the context menu to show the main window. Closing the main window minimises to the tray by default; use **Exit** to shut down completely.
- `PowerPlanController.exe --list` — Prints the detected active and available power plans (CLI diagnostic mode).
- `PowerPlanController.exe --switch <GUID>` — Switches to the specified discovered power plan and confirms the active scheme.

## Configuration

User preferences are stored in `%APPDATA%\PowerPlanController\settings.json` by default, or in **portable mode** next to `PowerPlanController.exe` whenever a sibling `settings.json`, `icons/` directory, or `portable.flag` file is present:

```json
{
  "version": 1,
  "start_minimized": true,
  "close_to_tray": true,
  "start_with_windows": false,
  "custom_icons": {}
}
```

- Custom icons chosen via **Change Icon...** are saved as `<config_dir>\icons\<guid>.ico` and referenced by relative filename so the entire folder remains portable. You can also drop `<guid>.ico` files directly into `icons/`.

- Missing, malformed, or unsupported-version files safely fall back to defaults.
- The active Windows power plan is **never** stored as authoritative configuration; Windows is always queried directly.
- **Start with Windows** adds or removes only the per-user `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\PowerPlanController` registry value when toggled by the user.

## Prerequisites & Build

Requires Windows 10/11 (x64), Rust stable (`x86_64-pc-windows-msvc`), Visual Studio 2022 Build Tools (**Desktop development with C++**), and the Windows 10/11 SDK.

```powershell
cargo fmt --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test
cargo build
cargo build --release
```

The standalone release executable is output at `target\release\PowerPlanController.exe`.

### Optional Installer (Inno Setup 6)

An optional installer script is included at [installer/power-plan-controller.iss](installer/power-plan-controller.iss). After building the release executable, compile it with Inno Setup 6 (`iscc installer\power-plan-controller.iss`). It defaults to a per-user install (`PrivilegesRequired=lowest`).

## Known Limitations

- **Traditional power plans vs. Modern Standby:** This utility manages traditional Windows power plans exposed via `powercfg.exe` and `PowerGetActiveScheme`. It does not claim full support for OEM-specific power modes or Modern Standby power-mode sliders.
- **Static executable & shortcut icons:** Only the running tray, main-window title-bar, and taskbar icons change dynamically. The embedded executable icon (`app.ico`), desktop shortcuts, and Start Menu shortcuts remain static by design.
- **Dual-mechanism external change detection:** `GUID_POWERSCHEME_PERSONALITY` notifications fire on personality changes; custom plans that share the same personality are caught by the conservative 15-second in-process `PowerGetActiveScheme` fallback.

## Troubleshooting

- **Tray icon not visible:** Check the Windows taskbar overflow chevron (`^`) and optionally pin Power Plan Controller in Windows Taskbar settings.
- **Switching fails with access denied:** Group Policy or OEM utilities may restrict certain power schemes; Power Plan Controller reports the error and keeps the real active plan displayed without escalating privileges.
- **Second launch exits immediately:** Single-instance protection prevents duplicate tray icons; locate the existing icon in the notification area.
- **Reset preferences:** Delete `%APPDATA%\PowerPlanController\settings.json` and restart the app.
