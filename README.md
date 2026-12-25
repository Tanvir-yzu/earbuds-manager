# Earbuds Manager (Windows 10/11)

A native Windows desktop application for discovering and managing Bluetooth
earbuds/headphones. Built in Rust with `egui`/`eframe`, `btleplug`, `tokio`,
WinRT Bluetooth APIs and Windows Core Audio / WASAPI.

The application is deliberately honest about hardware support: every feature is
either backed by a real Windows API, marked device-dependent, or disabled with an
explanation. Battery values and hardware command results are never fabricated.

## Features

### Implemented (verified against Windows APIs)

| Area | What works |
| --- | --- |
| BLE + Classic discovery | BLE advertisement scan (`btleplug`) and independent Windows Bluetooth audio device enumeration (WinRT `BluetoothDevice`), run as separate sources with per-source warnings |
| Deduplication / sorting | Merge by normalized MAC address, Windows state wins, BLE RSSI preserved; connected devices first |
| Device details | Name, address, transport, brand (advertised-name heuristic), paired state, real connection state, BLE RSSI |
| Device actions | **Pair / Unpair** via WinRT `DeviceInformationPairing`; **Connect / Disconnect** for BLE devices via `btleplug`; Classic audio connect/disconnect is disabled with an explanation because Windows does not expose it to desktop apps |
| Auto refresh | Windows connection/pairing state refreshes every 5 s in the background without a full BLE scan |
| Battery | Windows association endpoint `System.Devices.BatteryLife` and standard GATT Battery Service (`0x180F`/`0x2A19`), 60 s cache, manual refresh, in-app low-battery alert, explicit **N/A** |
| Audio endpoints | Real Windows output/input endpoint enumeration, friendly names and default marker via Core Audio (`IMMDeviceEnumerator`) |
| Volume / mute | Real output and capture endpoint volume/mute via `IAudioEndpointVolume` |
| Sound test | Left / Right / Stereo 440 Hz–4 kHz test tones rendered via WASAPI shared mode directly to the **selected** output endpoint; safe stop / auto stop (1.5 s), buffer owned by the render thread |
| Firmware info | Standard GATT Device Information Service (`0x180A`) manufacturer/model/firmware/hardware revision read; **N/A** when not exposed |
| Device adapters | `DeviceAdapter` trait + generic adapter, brand identification table, capability gating |
| Persistence | `%APPDATA%\EarbudsManager\config.ini` (theme, volumes, selected endpoints, tone frequency, alert threshold, toggles) |
| Logging | Structured file log `%APPDATA%\EarbudsManager\logs\earbuds-manager.log` with `YYYY-MM-DD HH:MM:SS LEVEL [module] message` |
| Settings | Theme, low-battery threshold/alerts, start-with-Windows (per-user `Run` registry key) |
| UI | Windows 11-style dark/light theme, responsive dashboard columns, device cards, connection badges, progress bars, loading/empty/error states, all nine pages preserved |

### Device-dependent (implemented via standard protocols; requires capable hardware)

- Battery percentage (overall) — only on devices that report battery to Windows
  or expose the GATT Battery Service.
- GATT device information (firmware/hardware/model/manufacturer) — only on
  devices exposing the Device Information Service over BLE.
- BLE Connect / Disconnect — only for BLE peripherals known to the Windows BLE
  cache (run a scan first).

### Not supported (disabled with in-app explanation)

- **Left / Right / Charging-case battery split** — the model, UI and adapter
  interface support these fields, but the standard Windows/GATT APIs only
  expose an aggregate level. Per-component values require a manufacturer-
  specific protocol adapter; none are implemented by default, so these show
  **N/A**.
- **ANC / Transparency / Equalizer commands** — no documented vendor protocol
  is implemented; controls are disabled and explain why. EQ sliders never
  pretend to change hardware.
- **Touch control remapping** — disabled with explanation.
- **Firmware updates** — disabled with explanation; only firmware *information*
  reading via GATT DIS is implemented.
- **Classic Bluetooth audio Connect / Disconnect** — Windows WinRT/Win32 does
  not expose profile connect/disconnect to desktop apps; use Pair/Unpair in the
  app or Windows Bluetooth settings.
- **Live microphone level metering** — input level controls the real capture
  endpoint volume; live metering is not implemented.

## Architecture

```
src/
  main.rs            eframe bootstrap, logging init
  app/
    mod.rs
    theme.rs         dark/light Visuals, typography fallbacks, theme colors
    ui.rs            eframe App, state, sidebar/topbar, all pages
  devices/
    mod.rs
    model.rs         EarbudDevice model (source, connection, paired, capabilities)
    bluetooth.rs     BLE scan, Windows enumeration, merge/dedupe, pair/unpair, BLE connect
    adapters.rs      DeviceAdapter trait, generic adapter, brand/capability profiles
    gatt.rs          GATT Device Information Service reader
  audio/
    mod.rs           platform-independent public API
    tone.rs          ToneSpec signal generation (unit tested)
    wasapi.rs        Core Audio endpoints/volume + WASAPI shared-mode renderer
  battery.rs         Windows AEP + GATT battery, BatteryReport/CachedBattery, N/A semantics
  config.rs          AppConfig load/save, %APPDATA% paths, Windows startup registration
  logging.rs         structured file logger
docs/
  hardware-test-checklist.md
installer/
  earbuds-manager.iss  Inno Setup x64 installer script
.github/workflows/ci.yml
Cargo.toml
```

### Concurrency and safety

- All heavy/blocking operations (Bluetooth scan, device actions, battery,
  firmware, automatic status refresh) run on worker threads and communicate via
  `crossbeam-channel`; the UI thread never blocks.
- Test-tone playback runs in a dedicated thread that owns all WASAPI buffer
  pointers. `TonePlayer::stop` / `Drop` sets a stop flag and joins the thread;
  dropping a previous player always happens before starting a new one.
- `unsafe` is confined to Windows FFI calls (`wasapi.rs` raw buffer/mix-format
  handling, logging timestamp); WASAPI buffer writes are bounded by the frame
  count returned by `GetBuffer`.
- Config writes are atomic (write `.tmp` then rename).

## Requirements

- Windows 10 1909+ / Windows 11 (x64)
- Rust stable toolchain with the `x86_64-pc-windows-msvc` target
  (`rustup default stable`)
- Visual Studio Build Tools (MSVC linker) — standard for Rust on Windows
- A Bluetooth adapter for scanning; for the installer, Inno Setup 6 (optional)

## Build and run

```powershell
# Debug build and run
cargo run

# Windows x64 release build
cargo build --release --locked
.\target\release\earbuds-manager.exe
```

Release artifact: `target\release\earbuds-manager.exe` (self-contained; no
runtime DLLs beyond standard Windows system libraries).

### Verification commands

```powershell
cargo fmt --all -- --check
cargo check
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
cargo build --release --locked
```

## Installer packaging

1. Install [Inno Setup 6](https://jrsoftware.org/isinfo.php) (or use the CI job,
   which installs it automatically).
2. Build the release binary: `cargo build --release --locked`.
3. Compile the installer:

```powershell
& "C:\Program Files (x86)\Inno Setup 6\ISCC.exe" "installer\earbuds-manager.iss"
```

Output: `dist\earbuds-manager-setup-x64.exe` (per-user install, no admin
required for the default directory).

## GitHub Actions CI

`.github/workflows/ci.yml` runs on `windows-latest`:

1. `cargo fmt --all -- --check`
2. `cargo clippy --all-targets -- -D warnings`
3. `cargo test --all-targets`
4. `cargo build --release --locked`
5. Packages and uploads `earbuds-manager-windows-x64.zip` (portable build)
6. On `workflow_dispatch` or `v*` tags: builds the Inno Setup installer and
   uploads it as an artifact.

## Configuration and logs

- Config: `%APPDATA%\EarbudsManager\config.ini`
- Logs: `%APPDATA%\EarbudsManager\logs\earbuds-manager.log`
- Startup registration: `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\EarbudsManager`

## Testing

- Unit tests (`cargo test`): config round-trip/malformed input, Bluetooth
  merge/dedupe/sorting with mocked devices, battery N/A/low-battery/cache
  logic, device model/profile capability gating, GATT info labels, tone signal
  generation (envelope, channel routing, amplitude bounds).
- Manual hardware checklist: [docs/hardware-test-checklist.md](docs/hardware-test-checklist.md)

## Known limitations

- Windows exposes no public API for Classic Bluetooth audio profile
  connect/disconnect; pairing/unpairing is the supported control path.
- QCY MeloBuds N20 and similar Classic-only earbuds do not expose battery,
  firmware information or vendor controls to standard Windows/GATT APIs; the
  app shows **N/A** and keeps proprietary controls disabled rather than faking
  results.
- GATT operations (battery, DIS, BLE connect) require the device to be
  reconnectable over BLE; they fail cleanly with a status message otherwise.
