# Earbuds Manager (Windows 10/11)

A native Windows desktop application for discovering and managing Bluetooth
earbuds/headphones. Built in Rust with `egui`/`eframe`, `btleplug`, `tokio`,
WinRT Bluetooth APIs and Windows Core Audio / WASAPI.

The application is deliberately honest about hardware support: every feature is
either backed by a real Windows API, marked device-dependent, or disabled with an
explanation. Battery values and hardware command results are never fabricated,
and BLE GATT connection state is always shown separately from Classic Bluetooth
audio connection state.

## Features

### Implemented (verified against Windows APIs on this machine unless noted)

| Area | Implementation |
| --- | --- |
| Persistent BLE service | One background worker owns the `btleplug` manager/adapter and subscribes to the `CentralEvent` stream for the app lifetime. Advertisement, `DeviceConnected` and `DeviceDisconnected` events update live GATT state immediately; the UI receives repaint notifications from the worker. |
| BLE + Classic discovery | Manual scan triggers an 8 s BLE advertisement scan (persistent service) and an independent WinRT Windows audio-device enumeration in parallel. Each source reports its own warning/error. |
| Connection state separation | `EarbudDevice.connected` = Windows/Classic audio state; `EarbudDevice.ble_connected` = BLE GATT state. Badges read `● Audio connected` / `● BLE GATT connected`; a merged dual-mode device shows the audio badge plus a secondary `BLE GATT: … (separate from audio)` line. |
| Deduplication and selection | Merge by normalized MAC address **and** by meaningful advertised name (handles dual-mode earbuds whose BLE side uses a randomized address). Windows state wins; BLE RSSI and `ble_connected` are preserved across periodic Windows refresh. Selected device is preserved across rescans/refreshes by stable identity (`win:<AEP id>` or address / name-key for static-random BLE addresses). |
| BLE relevance filtering | Drops obvious non-audio advertisers (mouse/keyboard/band/phone/TV/remote/…) and unnamed advertisers weaker than −80 dBm; unnamed close devices and custom-named devices are kept. |
| Device actions | **Pair / Unpair** via WinRT `DeviceInformationPairing`; **Connect (BLE) / Disconnect (BLE)** via the persistent BLE service (`btleplug`), with immediate UI state updates from both action completion and btleplug connection events. Classic audio connect/disconnect remains disabled with an explanation because Windows does not expose it to desktop apps. |
| Automatic refresh | `RefreshSchedule` runs from the egui update loop: Windows status every **5 s**, battery cache refresh every **60 s**, even when the user is idle. `ctx.request_repaint_after(next_due)` keeps the UI waking on schedule; all background workers call `ctx.request_repaint()` when they send results. |
| Battery | Windows association endpoint `System.Devices.BatteryLife` and standard GATT Battery Service (`0x180F`/`0x2A19`), 60 s cache, manual refresh, in-app low-battery alert, explicit **N/A** for unavailable values. |
| Request concurrency | Per-device `RequestTracker` for battery and firmware: prevents duplicate in-flight requests, enforces retry cooldown, assigns generations so late/stale results after cancel/refresh/scan are rejected, expires hung requests after 20 s with a UI notice, and allows parallel reads for different devices. |
| Audio endpoints | Core Audio (`IMMDeviceEnumerator`) output/input enumeration with friendly names and default marker. COM is initialized once per thread and kept initialized for the lifetime of endpoint operations. |
| Volume / mute | Real output and capture endpoint volume/mute via `IAudioEndpointVolume`. |
| Test tone | Left / Right / Stereo 440 Hz–4 kHz test tones rendered with WASAPI shared mode directly to the **selected** output endpoint. Normal completion drains the queued endpoint buffer (`GetCurrentPadding` → 0, timeout 2 s) before `Stop`; a user Stop cancels immediately (stop flag checked while writing and while draining). Buffer lifetime is owned by the render thread; `TonePlayer::stop/Drop` joins it. |
| Endpoint change detection | `AudioMonitor` worker polls Core Audio endpoints every 3 s and pushes changes (including default-device changes) to the UI; if the selected endpoint disappears the UI falls back to the new default. |
| Microphone metering | `IAudioMeterInformation::GetPeakValue` for the selected capture endpoint, sampled ~10 Hz by `AudioMonitor` while the Audio page is visible and shown as a live peak bar. |
| Firmware info | Standard GATT Device Information Service (`0x180A`) manufacturer/model/firmware/hardware revision read; **N/A** when not exposed. |
| Device adapters | `DeviceAdapter` trait + `GenericAdapter` + `QcyMeloBudsAdapter` placeholder. Brand detection is by advertised name. |
| Persistence | `%APPDATA%\EarbudsManager\config.ini` (theme, volumes, selected endpoints, tone frequency, alert threshold, toggles), atomic write. |
| Logging | Structured file log `%APPDATA%\EarbudsManager\logs\earbuds-manager.log` (`YYYY-MM-DD HH:MM:SS LEVEL [module] message`). |
| Settings | Theme, low-battery threshold/alerts, start-with-Windows (HKCU Run key). |
| UI | Windows 11-style dark/light theme, responsive dashboard, device cards, connection badges, battery bars, loading/empty/error/timeout states; all nine pages preserved. |

### Device-dependent (implemented via standard protocols; needs capable hardware)

- Overall battery percentage — only on devices that report battery to Windows or
  expose the GATT Battery Service.
- GATT device information (firmware/hardware/model/manufacturer) — only on
  devices exposing the Device Information Service over BLE.
- BLE Connect/Disconnect and live BLE GATT state — only for BLE peripherals
  known to the Windows BLE cache / emitting btleplug events.
- Live microphone peak — needs an active capture endpoint exposing a meter.

### Not supported / unverified hardware (disabled with in-app explanation)

- **QCY MeloBuds N20 vendor features** (separate left/right/case battery, ANC,
  transparency, EQ, touch controls): research found no publicly documented or
  authorized QCY MeloBuds N20 protocol. Only community reverse-engineering
  efforts exist for other QCY models (e.g. OpenQCY Desktop targeting other
  services; RCSP/Jieli protocol for some models), and the tested MeloBuds N20
  exposes no reachable BLE GATT service to this PC while connected over Classic
  Bluetooth. `QcyMeloBudsAdapter` therefore identifies the device and documents
  why every control is disabled; no unverified writes are sent and no battery
  values are synthesized.
- **Left / Right / Charging-case battery split** on standard Windows/GATT only:
  the model/UI/adapter interface supports these fields, but standard APIs expose
  only an aggregate level; per-component values show **N/A** unless a verified
  vendor adapter populates them.
- **ANC / Transparency / Equalizer commands** — disabled with reason (generic
  and QCY profiles expose no verified protocol).
- **Touch control remapping** — disabled with reason.
- **Firmware updates** — disabled with reason; only firmware info reading via
  GATT DIS is implemented.
- **Classic Bluetooth audio Connect / Disconnect** — Windows does not expose
  profile connect/disconnect to desktop apps; use Pair/Unpair or Windows
  Bluetooth settings.

## Architecture

```
src/
  main.rs            eframe bootstrap, logging init
  tasks.rs           NotifyFn, RequestTracker (dedupe/generations/timeout), RefreshSchedule
  app/
    mod.rs
    theme.rs         dark/light Visuals, typography fallbacks, theme colors
    ui.rs            eframe App, state, sidebar/topbar, all pages, workers integration
  devices/
    mod.rs
    model.rs         EarbudDevice (source, audio/BLE state, identity, N/A labels), relevance filter
    ble.rs           persistent BleService worker, btleplug events, BLE connection registry
    bluetooth.rs     Windows enumeration, merge/dedupe/selection, WinRT pair/unpair
    adapters.rs      DeviceAdapter trait, GenericAdapter, QcyMeloBudsAdapter, brand profiles
    gatt.rs          GATT Device Information Service reader
  audio/
    mod.rs           platform-independent public API
    tone.rs          ToneSpec signal generation + drain decision (unit tested)
    wasapi.rs        Core Audio endpoints/volume/mute/meter, WASAPI renderer, AudioMonitor
  battery.rs         Windows AEP + GATT battery, BatteryReport/CachedBattery, N/A semantics
  config.rs          AppConfig load/save, %APPDATA% paths, Windows startup registration
  logging.rs         structured file logger
docs/
  hardware-test-checklist.md
installer/
  earbuds-manager.iss  Inno Setup x64 installer script (used by CI)
packaging/
  install.ps1, uninstall.ps1, install.cmd   per-user installer logic
  build-installer.ps1  builds dist\earbuds-manager-setup-x64.exe with built-in IExpress
.github/workflows/ci.yml
Cargo.toml
```

### Concurrency and safety

- UI thread never blocks: Windows scan/refresh, pair/unpair, battery, firmware,
  BLE service, audio monitor and WASAPI playback run on worker threads and use
  `crossbeam-channel` / tokio mpsc.
- Persistent workers (`BleService`, `AudioMonitor`) own a stop flag and are
  joined on `Drop`; WASAPI `TonePlayer::stop/Drop` sets a stop flag and joins its
  thread. One-shot request workers are tracked by generation so late results are
  discarded, with a 20 s UI-side timeout.
- `unsafe` is confined to Windows FFI (`wasapi.rs` raw buffer/mix-format
  handling, logging timestamp); WASAPI buffer writes are bounded by the frame
  count returned by `GetBuffer` and the buffer remains owned by the render
  thread for its whole lifetime.
- Config writes are atomic (`.tmp` then rename).

## Requirements

- Windows 10 1909+ / Windows 11 (x64)
- Rust stable toolchain (`x86_64-pc-windows-msvc`) + Visual Studio Build Tools
- Bluetooth adapter for scanning; a microphone for live peak metering

## Build and run

```powershell
cargo run                        # debug
cargo build --release --locked   # Windows x64 release
.\target\release\earbuds-manager.exe
```

Release artifact: `target\release\earbuds-manager.exe` (self-contained).

### Verification commands

```powershell
cargo fmt --all -- --check
cargo check
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
cargo test hardware_test -- --ignored   # real WASAPI tone/stop, mic peak, endpoint volume (needs audio hardware)
cargo build --release --locked
```

## Packaging

### Portable ZIP

```powershell
# release binary + README + checklist → dist\earbuds-manager-windows-x64.zip
```

### Per-user installer (no admin required, built locally)

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File packaging\build-installer.ps1
# → dist\earbuds-manager-setup-x64.exe
```

The installer is an IExpress self-extracting package containing the release
binary and `install.ps1` / `uninstall.ps1`. It installs to
`%LOCALAPPDATA%\Earbuds Manager`, creates a Start Menu shortcut, registers an
`HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\EarbudsManager` entry
and launches the app. Uninstall removes the shortcut, registry entry and files.

### Inno Setup installer (CI / optional)

```powershell
cargo build --release --locked
& "C:\Program Files (x86)\Inno Setup 6\ISCC.exe" "installer\earbuds-manager.iss"
# → dist\earbuds-manager-setup-x64.exe
```

## GitHub Actions CI

`.github/workflows/ci.yml` on `windows-latest`:

1. `cargo fmt --all -- --check`
2. `cargo clippy --all-targets -- -D warnings`
3. `cargo test --all-targets`
4. `cargo build --release --locked`
5. Uploads `earbuds-manager-windows-x64.zip`
6. On `workflow_dispatch` / `v*` tags: builds the Inno Setup installer and
   uploads it as an artifact.

## Configuration and logs

- Config: `%APPDATA%\EarbudsManager\config.ini`
- Logs: `%APPDATA%\EarbudsManager\logs\earbuds-manager.log`
- Startup registration: `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\EarbudsManager`

## Testing and verification status

- Unit tests (`cargo test --all-targets`): config round-trip/malformed input,
  mocked Bluetooth merge/dedupe/selection/RSSI preservation, randomized BLE
  addressing, BLE relevance filtering, BLE connection state transitions,
  request tracker (dedupe, generations, cooldown, timeout, cancel-all),
  refresh schedule (5 s / 60 s, long-idle catch-up), battery N/A/low-battery/
  cache, device model/badges, adapters/QCY profile, GATT info labels, tone
  signal/envelope/routing and drain decisions.
- Hardware verification tests (`#[ignore]`, run manually): WASAPI tone completes
  after draining (`hardware_test_tone_completes_without_error`), user stop is
  prompt (`hardware_test_user_stop_is_prompt`), microphone peak reads a value,
  endpoint volume reads.
- Manual hardware checklist: [docs/hardware-test-checklist.md](docs/hardware-test-checklist.md)

## Known limitations

- Windows exposes no public API for Classic Bluetooth audio profile
  connect/disconnect; pairing/unpairing is the supported control path.
- No verified vendor protocol for QCY MeloBuds N20 (or other brands) is
  implemented, so vendor controls and per-component battery remain disabled /
  N/A rather than guessed.
- GATT operations require the device to be reachable over BLE; otherwise they
  fail/timeout cleanly with a status notice.
- Automated CI runs cannot drive physical Bluetooth/audio hardware; hardware
  items must be verified with the manual checklist.
