//! Windows Core Audio / WASAPI integration.
//!
//! * Endpoint enumeration, volume, mute and peak metering via Core Audio
//!   (`IMMDeviceEnumerator`, `IAudioEndpointVolume`, `IAudioMeterInformation`).
//! * COM is initialized once per thread and kept initialized for the lifetime of
//!   that thread's endpoint operations.
//! * Test-tone playback is rendered in shared mode directly to the selected
//!   output endpoint via `IAudioClient` + `IAudioRenderClient` (WASAPI), and
//!   normal completion drains queued audio before stopping.
//! * A background monitor detects endpoint list/default changes and samples the
//!   microphone peak meter while the Audio page is visible.

use std::cell::Cell;
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crossbeam_channel::Receiver;
use windows::Win32::Foundation::{PROPERTYKEY, RPC_E_CHANGED_MODE};
use windows::Win32::Media::Audio::Endpoints::{IAudioEndpointVolume, IAudioMeterInformation};
use windows::Win32::Media::Audio::{
    AUDCLNT_SHAREMODE_SHARED, DEVICE_STATE_ACTIVE, EDataFlow, IAudioClient, IAudioRenderClient,
    IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, WAVEFORMATEX, WAVEFORMATEXTENSIBLE,
    eCapture, eConsole, eRender,
};
use windows::Win32::System::Com::StructuredStorage::{
    PROPVARIANT, PropVariantClear, PropVariantToStringAlloc,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT, COINIT_APARTMENTTHREADED, COINIT_MULTITHREADED, CoCreateInstance,
    CoInitializeEx, CoTaskMemFree, STGM_READ,
};
use windows::core::{GUID, HSTRING, PWSTR};

use super::AudioEndpoint;
use super::tone::{ToneSpec, should_continue_drain};
use crate::tasks::NotifyFn;

const WAVE_FORMAT_PCM: u16 = 1;
const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;
const WAVE_FORMAT_EXTENSIBLE: u16 = 0xFFFE;
const SUBTYPE_PCM: GUID = GUID::from_u128(0x00000001_0000_0010_8000_00aa00389b71);
const SUBTYPE_IEEE_FLOAT: GUID = GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);
const PKEY_DEVICE_FRIENDLY_NAME: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0),
    pid: 14,
};
const DRAIN_TIMEOUT: Duration = Duration::from_secs(2);

thread_local! {
    /// `Some(true)` = initialized and owned by this thread; `Some(false)` =
    /// already initialized with a different apartment model (RPC_E_CHANGED_MODE).
    static COM_INITIALIZED: Cell<Option<bool>> = const { Cell::new(None) };
}

fn ensure_com_initialized_with(mode: COINIT) -> Result<(), String> {
    COM_INITIALIZED.with(|state| {
        if state.get().is_some() {
            return Ok(());
        }
        let hr = unsafe { CoInitializeEx(None, mode) };
        if hr.is_ok() {
            state.set(Some(true));
            Ok(())
        } else if hr == RPC_E_CHANGED_MODE {
            state.set(Some(false));
            Ok(())
        } else {
            Err(format!("COM initialization failed (0x{:08X})", hr.0 as u32))
        }
    })
}

/// Ensures COM is initialized on the calling (UI) thread and keeps it
/// initialized for the lifetime of the thread's endpoint operations.
pub fn ensure_com_initialized() -> Result<(), String> {
    ensure_com_initialized_with(COINIT_APARTMENTTHREADED)
}

fn enumerator() -> Result<IMMDeviceEnumerator, String> {
    unsafe { CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL) }
        .map_err(|error| format!("Core Audio is unavailable: {error}"))
}

fn pwstr_to_string(ptr: PWSTR) -> String {
    if ptr.is_null() {
        return String::new();
    }
    let text = unsafe { ptr.to_string() }.unwrap_or_default();
    unsafe { CoTaskMemFree(Some(ptr.0 as *const core::ffi::c_void)) };
    text
}

fn friendly_name(device: &IMMDevice) -> String {
    unsafe {
        let Ok(store) = device.OpenPropertyStore(STGM_READ) else {
            return "Unknown audio device".to_string();
        };
        let Ok(mut prop) = store.GetValue(&PKEY_DEVICE_FRIENDLY_NAME) else {
            return "Unknown audio device".to_string();
        };
        let name = match PropVariantToStringAlloc(&prop) {
            Ok(wide) => pwstr_to_string(wide),
            Err(_) => String::new(),
        };
        let _ = PropVariantClear(&mut prop as *mut PROPVARIANT);
        if name.trim().is_empty() {
            "Unknown audio device".to_string()
        } else {
            name
        }
    }
}

fn device_by_id(device_id: &str) -> Result<IMMDevice, String> {
    ensure_com_initialized()?;
    let enumerator = enumerator()?;
    let id = HSTRING::from(device_id);
    unsafe { enumerator.GetDevice(&id) }
        .map_err(|error| format!("Audio device is not available: {error}"))
}

fn endpoint_volume(device_id: &str) -> Result<IAudioEndpointVolume, String> {
    ensure_com_initialized()?;
    let device = device_by_id(device_id)?;
    unsafe { device.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None) }
        .map_err(|error| format!("Could not access the endpoint volume: {error}"))
}

fn list_endpoints(flow: EDataFlow) -> Result<Vec<AudioEndpoint>, String> {
    ensure_com_initialized()?;
    let enumerator = enumerator()?;
    let collection = unsafe { enumerator.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE) }
        .map_err(|error| format!("Could not enumerate audio endpoints: {error}"))?;

    let default_id = unsafe { enumerator.GetDefaultAudioEndpoint(flow, eConsole) }
        .ok()
        .and_then(|device| unsafe { device.GetId() }.ok())
        .map(pwstr_to_string)
        .unwrap_or_default();

    let count = unsafe { collection.GetCount() }
        .map_err(|error| format!("Could not count audio endpoints: {error}"))?;
    let mut endpoints = Vec::new();
    for index in 0..count {
        let Ok(device) = (unsafe { collection.Item(index) }) else {
            continue;
        };
        let Ok(id_ptr) = (unsafe { device.GetId() }) else {
            continue;
        };
        let id = pwstr_to_string(id_ptr);
        endpoints.push(AudioEndpoint {
            is_default: id.eq_ignore_ascii_case(&default_id),
            name: friendly_name(&device),
            id,
        });
    }
    endpoints.sort_by(|a, b| {
        b.is_default
            .cmp(&a.is_default)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok(endpoints)
}

pub fn list_output_devices() -> Result<Vec<AudioEndpoint>, String> {
    list_endpoints(eRender)
}

pub fn list_input_devices() -> Result<Vec<AudioEndpoint>, String> {
    list_endpoints(eCapture)
}

pub fn get_device_volume(device_id: &str) -> Result<f32, String> {
    let volume = endpoint_volume(device_id)?;
    unsafe { volume.GetMasterVolumeLevelScalar() }
        .map(|scalar| scalar.clamp(0.0, 1.0))
        .map_err(|error| format!("Could not read endpoint volume: {error}"))
}

pub fn set_device_volume(device_id: &str, scalar: f32) -> Result<(), String> {
    let volume = endpoint_volume(device_id)?;
    unsafe { volume.SetMasterVolumeLevelScalar(scalar.clamp(0.0, 1.0), ptr::null()) }
        .map_err(|error| format!("Could not set endpoint volume: {error}"))
}

pub fn get_device_mute(device_id: &str) -> Result<bool, String> {
    let volume = endpoint_volume(device_id)?;
    unsafe { volume.GetMute() }
        .map(|muted| muted.as_bool())
        .map_err(|error| format!("Could not read mute state: {error}"))
}

pub fn set_device_mute(device_id: &str, muted: bool) -> Result<(), String> {
    let volume = endpoint_volume(device_id)?;
    unsafe { volume.SetMute(muted, ptr::null()) }
        .map_err(|error| format!("Could not set mute state: {error}"))
}

/// Reads the current peak value (0.0..=1.0) of an endpoint's audio meter.
/// Used for live microphone level metering (`IAudioMeterInformation`).
pub fn get_microphone_peak(device_id: &str) -> Result<f32, String> {
    ensure_com_initialized()?;
    let device = device_by_id(device_id)?;
    let meter: IAudioMeterInformation = unsafe { device.Activate(CLSCTX_ALL, None) }
        .map_err(|error| format!("Could not access the audio meter: {error}"))?;
    unsafe { meter.GetPeakValue() }
        .map(|peak| peak.clamp(0.0, 1.0))
        .map_err(|error| format!("Could not read input peak level: {error}"))
}

#[derive(Debug)]
pub enum AudioMonitorUpdate {
    /// Output/input endpoint lists changed (device added/removed/default changed).
    Endpoints {
        outputs: Vec<AudioEndpoint>,
        inputs: Vec<AudioEndpoint>,
    },
    /// Live microphone peak level (0.0..=1.0).
    MicPeak(f32),
}

/// Background Core Audio monitor: detects endpoint changes and samples the
/// selected microphone's peak meter while metering is enabled.
pub struct AudioMonitor {
    update_rx: Receiver<AudioMonitorUpdate>,
    stop: Arc<AtomicBool>,
    metering: Arc<AtomicBool>,
    meter_device: Arc<Mutex<Option<String>>>,
    thread: Option<JoinHandle<()>>,
}

impl AudioMonitor {
    pub fn start(repaint: NotifyFn) -> Self {
        let (update_tx, update_rx) = crossbeam_channel::unbounded();
        let stop = Arc::new(AtomicBool::new(false));
        let metering = Arc::new(AtomicBool::new(false));
        let meter_device: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));

        let stop_thread = Arc::clone(&stop);
        let metering_thread = Arc::clone(&metering);
        let meter_device_thread = Arc::clone(&meter_device);

        let thread = thread::Builder::new()
            .name("audio-monitor".into())
            .spawn(move || {
                if ensure_com_initialized_with(COINIT_MULTITHREADED).is_err() {
                    return;
                }

                let mut last_outputs: Option<Vec<AudioEndpoint>> = None;
                let mut last_inputs: Option<Vec<AudioEndpoint>> = None;

                while !stop_thread.load(Ordering::SeqCst) {
                    if let (Ok(outputs), Ok(inputs)) = (list_output_devices(), list_input_devices())
                    {
                        let changed = last_outputs.as_ref() != Some(&outputs)
                            || last_inputs.as_ref() != Some(&inputs);
                        if changed {
                            last_outputs = Some(outputs.clone());
                            last_inputs = Some(inputs.clone());
                            if update_tx
                                .send(AudioMonitorUpdate::Endpoints { outputs, inputs })
                                .is_err()
                            {
                                return;
                            }
                            repaint();
                        }
                    }

                    // 3 seconds of 100 ms metering ticks per endpoint poll.
                    for _ in 0..30 {
                        if stop_thread.load(Ordering::SeqCst) {
                            return;
                        }
                        if metering_thread.load(Ordering::SeqCst) {
                            let device = meter_device_thread
                                .lock()
                                .ok()
                                .and_then(|guard| guard.clone());
                            if let Some(id) = device
                                && let Ok(peak) = get_microphone_peak(&id)
                            {
                                if update_tx.send(AudioMonitorUpdate::MicPeak(peak)).is_err() {
                                    return;
                                }
                                repaint();
                            }
                        }
                        thread::sleep(Duration::from_millis(100));
                    }
                }
            })
            .ok();

        Self {
            update_rx,
            stop,
            metering,
            meter_device,
            thread,
        }
    }

    /// Enables/disables microphone peak sampling and selects the capture endpoint.
    pub fn set_metering(&self, active: bool, device_id: Option<String>) {
        self.metering.store(active, Ordering::SeqCst);
        if let Ok(mut guard) = self.meter_device.lock() {
            *guard = device_id;
        }
    }

    pub fn try_recv(&self) -> Option<AudioMonitorUpdate> {
        self.update_rx.try_recv().ok()
    }
}

impl Drop for AudioMonitor {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SampleKind {
    Float32,
    Pcm16,
}

struct TonePlayerInner {
    stop: Arc<AtomicBool>,
    finished: Arc<AtomicBool>,
    error: Arc<Mutex<Option<String>>>,
    thread: Option<JoinHandle<()>>,
}

/// Handle to a running WASAPI test tone. Dropping it safely stops playback and
/// joins the render thread; the audio buffer is owned exclusively by that
/// thread for its whole lifetime.
pub struct TonePlayer {
    inner: TonePlayerInner,
}

impl TonePlayer {
    pub fn stop(&mut self) {
        self.inner.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.inner.thread.take() {
            let _ = thread.join();
        }
    }

    pub fn is_finished(&self) -> bool {
        self.inner.finished.load(Ordering::SeqCst)
            || self
                .inner
                .thread
                .as_ref()
                .is_none_or(JoinHandle::is_finished)
    }

    pub fn take_error(&self) -> Option<String> {
        self.inner
            .error
            .lock()
            .ok()
            .and_then(|mut guard| guard.take())
    }
}

impl Drop for TonePlayer {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Plays a short test tone on the selected output endpoint (or the default
/// output endpoint when `device_id` is `None` / empty).
pub fn play_test_tone(
    device_id: Option<&str>,
    frequency_hz: f32,
    volume: f32,
    left: bool,
    right: bool,
    duration_secs: f32,
) -> Result<TonePlayer, String> {
    let stop = Arc::new(AtomicBool::new(false));
    let finished = Arc::new(AtomicBool::new(false));
    let error: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));

    let stop_thread = Arc::clone(&stop);
    let finished_thread = Arc::clone(&finished);
    let error_thread = Arc::clone(&error);
    let device_id = device_id.filter(|id| !id.is_empty()).map(str::to_string);
    let gain = volume.clamp(0.0, 1.0) * 0.25;

    let thread = thread::Builder::new()
        .name("wasapi-tone".into())
        .spawn(move || {
            let result = render_tone(
                device_id.as_deref(),
                frequency_hz,
                gain,
                left,
                right,
                duration_secs,
                &stop_thread,
            );
            if let Err(message) = result {
                crate::logging::error("audio", format!("Test tone failed: {message}"));
                if let Ok(mut slot) = error_thread.lock() {
                    *slot = Some(message);
                }
            }
            finished_thread.store(true, Ordering::SeqCst);
        })
        .map_err(|error| format!("Could not start audio thread: {error}"))?;

    Ok(TonePlayer {
        inner: TonePlayerInner {
            stop,
            finished,
            error,
            thread: Some(thread),
        },
    })
}

fn render_tone(
    device_id: Option<&str>,
    frequency_hz: f32,
    gain: f32,
    left: bool,
    right: bool,
    duration_secs: f32,
    stop: &AtomicBool,
) -> Result<(), String> {
    ensure_com_initialized_with(COINIT_MULTITHREADED)?;
    let enumerator = enumerator()?;
    let device = match device_id {
        Some(id) => unsafe { enumerator.GetDevice(&HSTRING::from(id)) }
            .map_err(|error| format!("Selected output device is unavailable: {error}"))?,
        None => unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eConsole) }
            .map_err(|error| format!("No audio output device is available: {error}"))?,
    };

    let client: IAudioClient = unsafe { device.Activate(CLSCTX_ALL, None) }
        .map_err(|error| format!("Could not activate the audio client: {error}"))?;

    let mix_format = unsafe { client.GetMixFormat() }
        .map_err(|error| format!("Could not read the device mix format: {error}"))?;
    if mix_format.is_null() {
        return Err("Audio device returned no mix format.".into());
    }

    // Owns the CoTaskMem allocation for as long as the raw pointer is needed.
    struct MixFormatGuard(*mut WAVEFORMATEX);
    impl Drop for MixFormatGuard {
        fn drop(&mut self) {
            unsafe { CoTaskMemFree(Some(self.0 as *const core::ffi::c_void)) };
        }
    }
    let _mix_format_guard = MixFormatGuard(mix_format);
    let sample_kind = detect_sample_kind(mix_format)?;
    let (channels, sample_rate) = unsafe {
        let channels = ptr::read_unaligned(ptr::addr_of!((*mix_format).nChannels)).max(1) as usize;
        let sample_rate =
            ptr::read_unaligned(ptr::addr_of!((*mix_format).nSamplesPerSec)).max(8_000) as f32;
        (channels, sample_rate)
    };

    // 200 ms shared-mode buffer.
    let buffer_duration: i64 = 2_000_000;
    unsafe {
        client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            0,
            buffer_duration,
            0,
            mix_format,
            None,
        )
    }
    .map_err(|error| format!("Could not initialize WASAPI playback: {error}"))?;

    let render: IAudioRenderClient = unsafe { client.GetService() }
        .map_err(|error| format!("Could not get the render client: {error}"))?;
    let buffer_frames = unsafe { client.GetBufferSize() }
        .map_err(|error| format!("Could not read the audio buffer size: {error}"))?;

    let spec = ToneSpec::new(
        frequency_hz,
        duration_secs.max(0.05),
        gain,
        left,
        right,
        sample_rate,
    );

    unsafe { client.Start() }.map_err(|error| format!("Could not start playback: {error}"))?;

    let result = write_tone_frames(
        &client,
        &render,
        buffer_frames,
        channels,
        sample_rate,
        sample_kind,
        &spec,
        stop,
    )
    // On normal completion let the endpoint drain its queued frames so the
    // tail of the tone is not cut off. A user stop request cancels immediately.
    .and_then(|()| drain_queued_audio(&client, stop, DRAIN_TIMEOUT));

    let _ = unsafe { client.Stop() };
    let _ = unsafe { client.Reset() };
    result
}

/// Waits for the WASAPI endpoint buffer to drain, canceling immediately when a
/// stop is requested.
fn drain_queued_audio(
    client: &IAudioClient,
    stop: &AtomicBool,
    timeout: Duration,
) -> Result<(), String> {
    let started = Instant::now();
    loop {
        let padding = unsafe { client.GetCurrentPadding() }.map_err(|error| {
            format!("Could not read audio buffer padding while draining: {error}")
        })?;
        if !should_continue_drain(
            stop.load(Ordering::SeqCst),
            padding,
            started.elapsed(),
            timeout,
        ) {
            break;
        }
        thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn write_tone_frames(
    client: &IAudioClient,
    render: &IAudioRenderClient,
    buffer_frames: u32,
    channels: usize,
    sample_rate: f32,
    sample_kind: SampleKind,
    spec: &ToneSpec,
    stop: &AtomicBool,
) -> Result<(), String> {
    let mut frames_written: u64 = 0;
    while frames_written < spec.total_frames {
        if stop.load(Ordering::SeqCst) {
            break;
        }

        let padding = unsafe { client.GetCurrentPadding() }
            .map_err(|error| format!("Could not read audio buffer padding: {error}"))?;
        let available = buffer_frames.saturating_sub(padding);
        if available == 0 {
            thread::sleep(Duration::from_millis(5));
            continue;
        }

        let frames_to_write = available.min((spec.total_frames - frames_written) as u32);
        let data = unsafe { render.GetBuffer(frames_to_write) }
            .map_err(|error| format!("Could not acquire render buffer: {error}"))?;
        if data.is_null() {
            return Err("Audio device returned a null render buffer.".into());
        }

        fill_buffer(
            data,
            frames_written,
            frames_to_write as usize,
            channels,
            sample_kind,
            spec,
        );

        unsafe { render.ReleaseBuffer(frames_to_write, 0) }
            .map_err(|error| format!("Could not release render buffer: {error}"))?;
        frames_written += frames_to_write as u64;

        // Avoid busy-waiting while the device drains the buffer.
        let chunk_ms = (frames_to_write as f32 / sample_rate * 1000.0 * 0.5).clamp(1.0, 20.0);
        thread::sleep(Duration::from_millis(chunk_ms as u64));
    }
    Ok(())
}

fn detect_sample_kind(format_ptr: *const WAVEFORMATEX) -> Result<SampleKind, String> {
    let (tag, bits, channels) = unsafe {
        (
            ptr::read_unaligned(ptr::addr_of!((*format_ptr).wFormatTag)),
            ptr::read_unaligned(ptr::addr_of!((*format_ptr).wBitsPerSample)),
            ptr::read_unaligned(ptr::addr_of!((*format_ptr).nChannels)),
        )
    };

    let subtype = if tag == WAVE_FORMAT_EXTENSIBLE {
        let extended = unsafe { ptr::read_unaligned(format_ptr as *const WAVEFORMATEXTENSIBLE) };
        Some(unsafe { ptr::read_unaligned(ptr::addr_of!(extended.SubFormat)) })
    } else {
        None
    };

    let is_float =
        subtype == Some(SUBTYPE_IEEE_FLOAT) || (subtype.is_none() && tag == WAVE_FORMAT_IEEE_FLOAT);
    let is_pcm = subtype == Some(SUBTYPE_PCM) || (subtype.is_none() && tag == WAVE_FORMAT_PCM);

    if is_float && bits == 32 {
        Ok(SampleKind::Float32)
    } else if is_pcm && bits == 16 {
        Ok(SampleKind::Pcm16)
    } else {
        Err(format!(
            "Unsupported audio mix format (tag=0x{tag:04X}, {bits} bits, {channels} channels)."
        ))
    }
}

fn fill_buffer(
    data: *mut u8,
    start_frame: u64,
    frames: usize,
    channels: usize,
    sample_kind: SampleKind,
    spec: &ToneSpec,
) {
    let bytes_per_sample = match sample_kind {
        SampleKind::Float32 => 4,
        SampleKind::Pcm16 => 2,
    };
    let mut offset = 0usize;
    for index in 0..frames {
        let frame = start_frame + index as u64;
        for channel in 0..channels {
            let value = spec.channel_sample(frame, channel, channels);
            match sample_kind {
                SampleKind::Float32 => {
                    let bytes = value.to_le_bytes();
                    // SAFETY: `data` points to `frames * channels * bytes_per_sample`
                    // bytes owned by WASAPI for the duration of this call.
                    unsafe {
                        ptr::copy_nonoverlapping(bytes.as_ptr(), data.add(offset), 4);
                    }
                }
                SampleKind::Pcm16 => {
                    let sample = (value * i16::MAX as f32) as i16;
                    let bytes = sample.to_le_bytes();
                    unsafe {
                        ptr::copy_nonoverlapping(bytes.as_ptr(), data.add(offset), 2);
                    }
                }
            }
            offset += bytes_per_sample;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires a Windows audio output device"]
    fn hardware_test_tone_completes_without_error() {
        let player = play_test_tone(None, 440.0, 0.25, true, true, 0.3).expect("tone start");
        let deadline = Instant::now() + Duration::from_secs(5);
        while !player.is_finished() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(20));
        }
        assert!(player.is_finished(), "tone did not finish within timeout");
        assert_eq!(player.take_error(), None);
    }

    #[test]
    #[ignore = "requires a Windows audio output device"]
    fn hardware_test_user_stop_is_prompt() {
        let mut player = play_test_tone(None, 440.0, 0.25, false, true, 1.5).expect("tone start");
        thread::sleep(Duration::from_millis(100));
        let started = Instant::now();
        player.stop();
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "stop took too long: {:?}",
            started.elapsed()
        );
        assert_eq!(player.take_error(), None);
    }

    #[test]
    #[ignore = "requires a Windows audio input device"]
    fn hardware_test_microphone_peak_reads_value() {
        let inputs = list_input_devices().expect("input endpoints");
        if let Some(device) = inputs
            .iter()
            .find(|d| d.is_default)
            .or_else(|| inputs.first())
        {
            let peak = get_microphone_peak(&device.id).expect("peak read");
            assert!((0.0..=1.0).contains(&peak));
        }
    }

    #[test]
    #[ignore = "requires Windows Core Audio endpoints"]
    fn hardware_test_endpoint_volume_read() {
        let outputs = list_output_devices().expect("output endpoints");
        if let Some(device) = outputs
            .iter()
            .find(|d| d.is_default)
            .or_else(|| outputs.first())
        {
            let volume = get_device_volume(&device.id).expect("volume read");
            assert!((0.0..=1.0).contains(&volume));
        }
    }
}
