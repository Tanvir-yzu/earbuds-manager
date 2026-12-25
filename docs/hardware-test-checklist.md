# Earbuds Manager — Manual Hardware Test Checklist

Run this checklist on a Windows 10/11 x64 machine with a Bluetooth adapter and at
least one paired audio device. Mark each item **PASS / FAIL / BLOCKED (N/A)** and
record the device model, Windows build, and log excerpt
(`%APPDATA%\EarbudsManager\logs\earbuds-manager.log`) for any failure.

## 1. Startup, persistence and logs

- [ ] First launch creates `%APPDATA%\EarbudsManager\config.ini` and
      `%APPDATA%\EarbudsManager\logs\earbuds-manager.log`.
- [ ] Log contains `Started Earbuds Manager ...` with the endpoint counts.
- [ ] Toggle **Theme** (dark/light), change the volume, restart the app:
      theme, volume and selected devices are restored.
- [ ] Corrupt a line in `config.ini` (e.g. `volume_percent=abc`), restart:
      the app still starts and falls back to defaults for that value.
- [ ] Close the window: log ends with `Shutdown complete`.

## 2. Bluetooth scanning and device management

- [ ] **Devices → Scan Bluetooth Devices** finishes after ~8 seconds and lists
      nearby BLE advertisers plus Windows paired audio devices.
- [ ] The paired earbuds appear **once** (no duplicate row when the same MAC is
      seen through both BLE and Windows).
- [ ] Paired earbuds show `Paired`, `● Connected` / `○ Not connected`, address
      and `Signal strength: N/A` or a dBm value for BLE devices.
- [ ] Non-audio Windows devices (mouse, keyboard, phone) are not listed.
- [ ] Disconnect the earbuds in Windows: within ~5–10 seconds the status badge
      flips to `○ Not connected` without pressing Scan.
- [ ] **Refresh Status** updates connection state immediately.
- [ ] Scan warning path: disable Bluetooth and scan — a clear error message is
      shown (no crash, no hang).
- [ ] **Pair** on an unpaired Windows device (supported device only): Windows
      pairing completes, status becomes `Paired`; **Unpair** removes pairing.
- [ ] On a Windows Classic device, the Connect/Disconnect buttons are disabled
      with an explanation that Windows manages Classic audio connections.
- [ ] On a BLE advertiser, **Connect** / **Disconnect** drives the GATT
      connection (device dependent).

## 3. Battery

- [ ] A device that reports battery to Windows shows the real percentage
      (`Source: Windows Bluetooth`).
- [ ] A BLE device with a standard GATT Battery Service (0x180F/0x2A19) shows
      the real percentage (`Source: GATT Battery Service`).
- [ ] A Classic-only earbud with no battery reporting shows **N/A** for overall,
      left, right, case and source — never a fabricated number.
- [ ] Per-component values (left / right / case) are shown as percentages only
      if the integrated protocol provides them; otherwise **N/A**.
- [ ] Set the alert threshold above the current battery level with alerts
      enabled: the yellow low-battery banner appears on Dashboard/Battery and
      disappears when alerts are disabled.
- [ ] Battery values refresh after the cache TTL (60 s) or with **Refresh**.

## 4. Audio (Core Audio / WASAPI)

- [ ] Audio page lists real Windows output and input devices with the default
      device marked `(default)`.
- [ ] Changing **Output Device** updates the volume slider to that endpoint's
      real Windows level.
- [ ] Moving the output volume slider changes the Windows volume mixer value
      for that endpoint; **Mute output** matches Windows mute state.
- [ ] **Play Left** plays a 440 Hz tone only in the left channel of the selected
      output device; **Play Right** only right; **Play Both** both.
- [ ] Tone stops automatically after 1.5 s and status reads
      `Test tone finished.`
- [ ] Pressing **Stop** during playback stops immediately and status reads
      `Test tone stopped.`
- [ ] Rapidly pressing Play Left / Play Right / Play Both / Stop never crashes
      or leaves a tone stuck.
- [ ] Selecting a disconnected output device and playing shows a clear error
      message instead of silence without explanation.
- [ ] Microphone selection, input level slider and **Mute microphone** change
      the real Windows capture endpoint; the app clearly notes that live input
      metering is not implemented.

## 5. Earbud features

- [ ] Brand/model row shows detected brand from the advertised name or
      `Unknown`; capabilities are never enabled without a documented protocol.
- [ ] ANC & Transparency, Equalizer and Touch Controls are disabled with an
      explanation for devices without an implemented protocol.
- [ ] Firmware page reads GATT Device Information Service values (0x180A) when
      exposed; otherwise shows N/A and states the service is not exposed.
- [ ] "Check for Firmware Updates" is disabled and explains that no documented
      update protocol is implemented.
- [ ] No page ever shows a success message for a hardware command that was not
      actually executed.

## 6. Settings and UI

- [ ] Window minimum size 900×600 keeps all controls reachable; narrow widths
      reflow dashboard cards into a single column.
- [ ] Dark and light themes keep text, badges and controls legible.
- [ ] Device cards show selection border, connection badge, battery and signal
      strength where available.
- [ ] Loading, empty and error states are visible during scan, battery read,
      firmware read and audio refresh.
- [ ] Settings → **Start application with Windows** creates/removes
      `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\EarbudsManager`.

## 7. Device-dependent items to verify with known hardware

These require a specific device/protocol and cannot be validated with a generic
Classic-only earbud:

- [ ] Windows AEP battery reporting (`System.Devices.BatteryLife`) on a device
      that exposes battery to Windows Settings.
- [ ] GATT Battery Service reading on a BLE device exposing 0x180F.
- [ ] GATT Device Information Service firmware/hardware revision reading.
- [ ] BLE Connect / Disconnect on a connectable BLE peripheral.
- [ ] Per-earbud and charging-case battery levels (requires a manufacturer
      adapter implementing the vendor protocol; none are included by default).
