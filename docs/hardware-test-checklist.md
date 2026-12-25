# Earbuds Manager — Manual Hardware Test Checklist

Run this checklist on a Windows 10/11 x64 machine with a Bluetooth adapter and at
least one paired audio device. Mark each item **PASS / FAIL / BLOCKED (N/A)** and
record the device model, Windows build, and log excerpt
(`%APPDATA%\EarbudsManager\logs\earbuds-manager.log`) for any failure.

## Honest feature-support matrix

| Feature | Support level | Notes |
| --- | --- | --- |
| BLE advertisement scan + filtering | Implemented | Persistent `btleplug` service; non-audio keyword filter; unnamed weak ads dropped |
| Windows Classic audio enumeration | Implemented | WinRT `BluetoothDevice`, audio class only; pairing state from `BluetoothDevice::DeviceInformation()` |
| Merge/dedupe/RSSI preservation | Implemented | By MAC and meaningful name; RSSI/`ble_connected` preserved across Windows refresh |
| Selection preserved across scans | Implemented | Stable identity (`win:<AEP id>`, address, or name key for static-random BLE) |
| BLE GATT connect/disconnect + live state | Implemented (device-dependent) | `btleplug` events `DeviceConnected`/`DeviceDisconnected`; shown separately from audio state |
| Pair / Unpair Windows device | Implemented (device-dependent) | WinRT `DeviceInformationPairing` |
| Classic audio connect/disconnect | Unsupported | Windows exposes no app API; disabled button with explanation |
| Auto refresh (status 5 s / battery 60 s) | Implemented | Works while idle via scheduled repaint + worker repaint notifications |
| Battery overall (Windows AEP / GATT 0x180F) | Device-dependent | Real value or **N/A**; never synthesized |
| Per-earbud / case battery | Unsupported without vendor protocol | Fields exist in model/UI; **N/A** for generic devices |
| Low-battery alert / cache / timeout | Implemented | In-app banner, 60 s TTL, 20 s request timeout notice |
| Core Audio endpoints / volume / mute | Implemented | Persistent per-thread COM initialization |
| WASAPI test tone (left/right/both) | Implemented (device-dependent) | Rendered to selected output; drains queued audio before stop; immediate user stop |
| Endpoint change detection | Implemented | 3 s poll of Windows endpoints; falls back to new default |
| Live microphone peak meter | Implemented (device-dependent) | `IAudioMeterInformation::GetPeakValue`, ~10 Hz while Audio page open |
| GATT firmware/hardware/model info | Device-dependent | DIS `0x180A`; **N/A** when not exposed |
| Vendor ANC / transparency / EQ / touch / per-component battery | Unsupported (no verified protocol) | QCY MeloBuds N20 and generic brands disabled with reason; no unverified commands |
| Firmware update | Unsupported | Disabled with explanation |
| Logging / config / startup toggle | Implemented | `%APPDATA%` config and log; HKCU Run key |

## 1. Startup, persistence and logs

- [ ] First launch creates `%APPDATA%\EarbudsManager\config.ini` and
      `%APPDATA%\EarbudsManager\logs\earbuds-manager.log`.
- [ ] Log contains `Started Earbuds Manager ...` with endpoint counts.
- [ ] Toggle **Theme**, change volume, select audio device, restart: settings
      are restored.
- [ ] Corrupt a line in `config.ini` (e.g. `volume_percent=abc`), restart: app
      still starts with default for that value.
- [ ] Close the window: log ends with `Shutdown complete` (workers joined,
      no hang beyond ~1 s).

## 2. Bluetooth scanning and device management

- [ ] **Devices → Scan Bluetooth Devices** completes after ~8 s (BLE scan and
      Windows enumeration run in parallel; neither blocks the UI).
- [ ] Paired audio device appears once; no duplicate row when seen through both
      BLE (including randomized address) and Windows.
- [ ] Device card shows `● Audio connected` / `○ Not connected` for classic
      audio, address, paired state, signal strength (`N/A` if unknown), battery
      (`N/A` if unknown).
- [ ] A device with both links shows a secondary `BLE GATT: … (separate from
      audio)` line; BLE GATT connected is never displayed as audio connected.
- [ ] Unrelated BLE advertisers (mouse/keyboard/Mi Band/phone/TV remote) are not
      listed; custom-named earbuds and close unnamed advertisers remain.
- [ ] Select a non-first device, scan again: the same device stays selected even
      if the list order changes.
- [ ] Disconnect the earbuds in Windows: within ~5–10 s the status flips to
      `○ Not connected` without pressing Scan (idle auto-refresh).
- [ ] Dashboard **Recent Activity** shows `Automatic status refreshes` increasing
      roughly every 5 s while the app is idle.
- [ ] **Refresh Status** updates connection state immediately.
- [ ] Disable Bluetooth and scan: clear warning/error is shown, no crash/hang;
      Windows sources still refresh if they work.
- [ ] **Pair** on an unpaired Windows device completes and status becomes
      `Paired`; **Unpair** removes pairing.
- [ ] Classic Connect/Disconnect buttons are disabled with an explanation.
- [ ] BLE advertiser: **Connect (BLE)** changes state to `● BLE GATT connected`
      immediately (action result + btleplug event); **Disconnect (BLE)** updates
      back immediately. Unplugging/going out of range updates via events.
- [ ] Verify RSSI is still shown after several 5 s Windows refreshes.

## 3. Battery

- [ ] Device reporting battery to Windows shows real percentage
      (`Source: Windows Bluetooth`).
- [ ] BLE device with GATT Battery Service shows real percentage
      (`Source: GATT Battery Service`).
- [ ] Classic-only earbud without battery reporting shows **N/A** for overall,
      left, right, case and source — never a fabricated number.
- [ ] Per-component values show percentages only if a verified adapter provides
      them; otherwise **N/A**.
- [ ] Battery auto-refresh occurs after the 60 s TTL while idle; **Refresh**
      forces a new request immediately.
- [ ] Rapidly pressing Refresh / switching devices never shows duplicate spinners
      for the same device; a late result from an earlier request does not
      overwrite the newer result.
- [ ] Simulate an unreachable/hung device: after 20 s the spinner stops and a
      timeout notice appears; Refresh retries.
- [ ] Set the alert threshold above current battery with alerts enabled: yellow
      low-battery banner appears; disabling alerts hides it.

## 4. Audio (Core Audio / WASAPI)

- [ ] Audio page lists real output/input devices with `(default)` marker.
- [ ] Changing **Output Device** updates the volume slider to that endpoint's
      real Windows level; slider/mute change the Windows volume mixer.
- [ ] **Play Left** plays a 440 Hz tone only in the left channel of the selected
      output device; **Play Right** only right; **Play Both** both.
- [ ] Normal completion lets the last ~200 ms buffer drain (no abrupt cut) and
      status reads `Test tone finished.`
- [ ] Pressing **Stop** during playback cancels immediately and status reads
      `Test tone stopped.`
- [ ] Rapidly pressing Play Left / Right / Both / Stop never crashes or leaves a
      stuck tone.
- [ ] Selecting a disconnected output device and playing shows a clear error
      message.
- [ ] Unplug/replug a USB headset or change the Windows default output while the
      app is open: within ~3 s the Audio page lists update; if the selected
      endpoint disappeared it switches to the new default.
- [ ] Microphone selection, **Input level** slider and **Mute microphone** change
      the real capture endpoint.
- [ ] With the Audio page open, speaking into the microphone moves the **Live
      peak level** bar; the bar returns to 0 when leaving the page.
- [ ] Hardware verification tests: `cargo test hardware_test -- --ignored`
      passes on a machine with audio devices.

## 5. Earbud features and adapters

- [ ] Brand/model row shows detected brand or `Unknown`; capabilities are never
      enabled without a verified protocol.
- [ ] QCY MeloBuds N20: ANC, transparency, EQ and Touch Controls are disabled and
      show the QCY-specific explanation that no publicly documented/authorized
      protocol is implemented; no battery or success is fabricated.
- [ ] Other brands show the generic "no documented protocol" explanation.
- [ ] Firmware page reads GATT Device Information Service values (0x180A) when
      exposed; otherwise shows N/A and states the service is not exposed.
- [ ] "Check for Firmware Updates" is disabled with explanation.
- [ ] No page ever shows a success message for a hardware command that was not
      actually executed.

## 6. Settings and UI

- [ ] Window minimum size 900×600 keeps all controls reachable; narrow width
      reflows dashboard cards into one column.
- [ ] Dark and light themes keep text, badges and controls legible.
- [ ] Device cards show selection border, connection badge, battery, signal
      strength and BLE secondary state where available.
- [ ] Loading, empty, error and timeout states are visible during scan, battery,
      firmware and audio operations.
- [ ] Settings → **Start application with Windows** creates/removes
      `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\EarbudsManager`.

## 7. Installer (Windows x64)

- [ ] `packaging\build-installer.ps1` produces
      `dist\earbuds-manager-setup-x64.exe`; running it installs to
      `%LOCALAPPDATA%\Earbuds Manager`, creates a Start Menu shortcut, registers
      an Uninstall entry and launches the app.
- [ ] Settings → Apps lists **Earbuds Manager** and uninstall removes files,
      shortcut and registry entry.
- [ ] Portable ZIP `dist\earbuds-manager-windows-x64.zip` runs
      `earbuds-manager.exe` without installation.

## 8. Device-dependent items requiring specific hardware

- [ ] Windows AEP battery reporting (`System.Devices.BatteryLife`).
- [ ] GATT Battery Service reading on a BLE device exposing 0x180F.
- [ ] GATT Device Information Service firmware/hardware revision reading.
- [ ] BLE event-driven connect/disconnect on a connectable BLE peripheral.
- [ ] Endpoint change detection with USB/Bluetooth audio hot-plug.
- [ ] Live microphone peak metering on a real capture device.
- [ ] Per-earbud and charging-case battery levels (requires a verified
      manufacturer adapter; none are included by default).
