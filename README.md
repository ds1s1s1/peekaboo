<div align="center">
<a name="readme-top"></a>

<img src="src-tauri/icons/icon.png" width="88" height="88" alt="Peekaboo Icon">

<br/>

# Peekaboo — بيكابو

### Effortless secondary-monitor blackout & true hardware backlight dimming for Windows.

**تعتيم الشاشات الثانوية وخفض سطوع الإضاءة الخلفية الحقيقي عبر DDC/CI بضغطة واحدة.**

An ultra-lightweight, **Rust-first** Windows 10/11 desktop utility built with **Tauri v2**, native click-through Win32 overlays, hardware **DDC/CI** backlight control, an inline frameless Windows Taskbar widget, and full **Arabic RTL / English LTR** support.

<br/>

[![Download Peekaboo-Setup.exe][badge-download]][releases-latest]

<br/>

[![Latest Release][badge-version]][releases-latest] &nbsp;
[![Windows 10/11 x64][badge-windows]][releases-latest] &nbsp;
[![Rust + Tauri v2][badge-stack]][tauri] &nbsp;
[![Zero-UAC Installer][badge-uac]](#installation--sha-256-verification) &nbsp;
[![Bilingual AR RTL / EN LTR][badge-bilingual]](#core-highlights)

<br/>

[Core Highlights](#core-highlights) &middot; [Installation & Verify](#installation--sha-256-verification) &middot; [Security & Privacy](#security--privacy) &middot; [Tech Stack & Build](#tech-stack--local-development) &middot; [License](#license)

</div>

> [!NOTE]
> **Peekaboo** runs **100% offline** with zero telemetry and restores every monitor's original hardware backlight brightness automatically on toggle-off, quit, or `Ctrl+C`. After a crash or power cut it does so at the next start. Because it is a free open-source utility distributed without a commercial Authenticode certificate, Windows SmartScreen may show a one-time prompt on first run — verify `Peekaboo-Setup.exe` against `SHA256SUMS.txt` or build from source in minutes.

---

## Core Highlights

| Feature | What It Does | الميزة |
| :--- | :--- | :--- |
| **Dual Software Blackout (`0–100%`)** | Spawns native Win32 click-through `#000000` overlays (`WS_EX_LAYERED \| WS_EX_TRANSPARENT \| WS_EX_TOPMOST \| WS_EX_TOOLWINDOW \| WS_EX_NOACTIVATE`) covering secondary displays including their taskbar, hidden at `0%` for zero DWM overhead. If every display is selected, blackout stops at `75%` so you can always see the controls. | **تعتيم الشاشة (`0–100%`)** — طبقة سوداء لا تعيق النقر ولا تسرق التركيز وتغطي الشاشة الثانوية بالكامل. |
| **Real DDC/CI Hardware Brightness** | Calls Windows `dxva2.dll` on a dedicated `45ms`-debounced Rust worker thread to dim the **actual physical backlight** of IPS/VA monitors, eliminating backlight glow in dark rooms. | **سطوع الشاشة الحقيقي (DDC/CI)** — يتحكم بإضاءة الشاشة الفعلية لإزالة توهج الخلفية في الغرف المظلمة. |
| **`"مع بعض"` / Link Together Toggle** | Synchronizes Screen Blackout (`0% → 100%`) and Hardware Backlight (`baseline → 0%`) proportionally in tandem — or unlink to control both sliders independently. | **زر «مع بعض»** — يزامن التعتيم والسطوع الحقيقي تلقائياً، أو يفصل بينهما للتحكم المستقل. |
| **Inline Clear-Glass Taskbar Widget** | Frameless transparent readout sitting cleanly **inside** the Windows Taskbar beside the System Tray chevron (`^`), revealing a feather-light Clear Glass slider on hover and supporting instant **±5% mouse-wheel** dimming. | **ودجت شريط المهام المدمج** — مؤشر شفاف داخل شريط المهام مع تمرير العجلة للتعتيم الفوري ±5%. |
| **4K & Mixed-DPI `PerMonitorV2` Ready** | Enforces Per-Monitor V2 DPI awareness on every Win32 thread with double-pass physical `SetWindowPos`, `WM_DPICHANGED` handling, and automatic Arabic RTL / English LTR taskbar detection. | **دعم كامل لشاشات 4K والـ DPI المختلط** — تغطية 100% بالبكسل الفعلي ودعم تلقائي لشريط المهام العربي RTL. |
| **Global Hotkey & Auto-Restore Safety** | Rebindable layout-independent shortcut (`Ctrl + Alt + D` default, works identically in Arabic & English keyboard layouts), per-user startup option, and guaranteed brightness restore on exit. | **اختصار عام واستعادة آمنة** — اختصار `Ctrl + Alt + D` يعمل مع لوحة المفاتيح العربية مع استعادة مضمونة للسطوع الأصلي. |

<p align="right"><a href="#readme-top">&#9650; back to top</a></p>

---

## Installation & SHA-256 Verification

### 1. Download
Download **`Peekaboo-Setup.exe`** and **`SHA256SUMS.txt`** from the [Latest GitHub Release][releases-latest].

### 2. Verify SHA-256 Checksum (PowerShell)
```powershell
Get-FileHash .\Peekaboo-Setup.exe -Algorithm SHA256
Get-Content .\SHA256SUMS.txt
```
Confirm the printed SHA-256 hash matches `SHA256SUMS.txt` byte-for-byte.

### 3. Zero-UAC Install & Express Upgrade
Run **`Peekaboo-Setup.exe`** (Windows 10 / 11 x64):
- Installs cleanly per-user into `%LOCALAPPDATA%\Peekaboo` (**no UAC elevation required**).
- Future updates auto-detect existing installations for **1-click Express Upgrade**, keeping your preferences in `%APPDATA%\Peekaboo\settings.json` intact.
- Uninstall via **Windows Settings → Installed Apps** or `Uninstall-Peekaboo.cmd`. It removes only Peekaboo's own files and keeps your settings in `%APPDATA%\Peekaboo`; delete that folder too if you do not want them.

<p align="right"><a href="#readme-top">&#9650; back to top</a></p>

---

## Security & Privacy

Peekaboo is engineered for defense-in-depth desktop hygiene and audited statically before every release:

| Hardening Control | Status | Verification |
| :--- | :---: | :--- |
| **ASLR & 64-bit High-Entropy VA** | `enabled` | `DYNAMICBASE` + `HIGHENTROPYVA` verified on `peekaboo.exe` & `Peekaboo-Setup.exe` |
| **DEP / NX Memory Protection** | `enabled` | `NXCOMPAT` enabled across release binaries |
| **Control Flow Guard (CFG)** | `enabled` | Compiled with `-C control-flow-guard` (`IMAGE_GUARD_CF_INSTRUMENTED`) |
| **Zero Local Path & PDB Leaks** | `clean` | `npm run release` builds with `--remap-path-prefix` + `/PDBALTPATH`, which strip all `C:\Users\` and project paths |
| **Strict Tauri v2 CSP & Capabilities** | `enforced` | `default-src 'self'`, zero shell/filesystem wildcards, validated IPC boundaries |
| **ZIP-Slip & AppData Isolation (SFX)** | `enforced` | `enclosed_name()` extraction guard + strict `%APPDATA%\Peekaboo` overlap rejection |
| **100% Offline & Zero Telemetry** | `guaranteed` | Zero network requests, zero analytics, zero bundled credentials |

<p align="right"><a href="#readme-top">&#9650; back to top</a></p>

---

## Tech Stack & Local Development

```text
peekaboo/
├── src-tauri/           # Rust core: Win32 overlays (dimmer.rs), DDC/CI engine (brightness.rs),
│                        # display enumeration & hot-plug (monitors.rs), RTL/LTR taskbar docking (window_fx.rs)
├── src/                 # Minimal React 19 + TypeScript + Tailwind v4 bilingual Flyout & inline Taskbar widget
├── installer/           # Custom opaque dark-mode Tauri v2 SFX installer (Peekaboo-Setup.exe, PKBOSFX1)
├── tests/               # UI tests (texts, hotkeys, flyout); Rust tests live next to the code
└── scripts/             # Release build and deterministic geometric PNG/ICO icon generator
```

**Requirements:** Rust 1.92+ (`x86_64-pc-windows-msvc`), Node.js 22+, and npm 10+ on Windows 10/11 x64.

```powershell
# Install dependencies
npm ci
npm --prefix installer ci

# Build both UIs and run all tests. They use fake monitors and temporary folders,
# so they never change your brightness, startup entry or installed copy.
npm test

# Lint & Clippy (zero warnings)
npm run lint
cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings
cargo clippy --manifest-path installer/src-tauri/Cargo.toml --all-targets -- -D warnings

# Build release/Peekaboo-Setup.exe + release/SHA256SUMS.txt
npm run release
```

<p align="right"><a href="#readme-top">&#9650; back to top</a></p>

---

## License

[MIT](./LICENSE) &copy; 2026 Peekaboo Contributors (`ds1s1s1`).

<br/>

<div align="center">
<img src="src-tauri/icons/icon.png" width="44" height="44" alt="Peekaboo Emblem">
<br/><br/>
<sub>Built in Rust for dark-room focus. <a href="#readme-top">&#9650; back to top</a></sub>
</div>

<!-- reference links -->

[releases-latest]: https://github.com/ds1s1s1/peekaboo/releases/latest
[tauri]: https://v2.tauri.app/

<!-- badges -->

[badge-download]: https://img.shields.io/badge/Download_Latest-Peekaboo--Setup.exe-F0B44C?style=for-the-badge&logo=windows&logoColor=141008&labelColor=14161D
[badge-version]: https://img.shields.io/badge/release-v1.0.0-F0B44C?style=for-the-badge&labelColor=14161D
[badge-windows]: https://img.shields.io/badge/Windows-10%20%7C%2011%20x64-F0B44C?style=for-the-badge&logo=windows&logoColor=white&labelColor=14161D
[badge-stack]: https://img.shields.io/badge/Rust-Tauri%20v2-7EC8E3?style=for-the-badge&logo=rust&logoColor=white&labelColor=14161D
[badge-uac]: https://img.shields.io/badge/Installer-Zero--UAC%20SFX-22C55E?style=for-the-badge&logo=shield&logoColor=white&labelColor=14161D
[badge-bilingual]: https://img.shields.io/badge/Bilingual-AR%20RTL%20%7C%20EN%20LTR-D9A441?style=for-the-badge&labelColor=14161D
