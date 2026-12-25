//! Windows audio subsystem: Core Audio endpoints/volume and WASAPI playback.

pub mod tone;

#[cfg(windows)]
mod wasapi;
#[cfg(windows)]
pub use wasapi::{
    TonePlayer, get_device_mute, get_device_volume, list_input_devices, list_output_devices,
    play_test_tone, set_device_mute, set_device_volume,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioEndpoint {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

#[cfg(not(windows))]
#[derive(Debug, Default)]
pub struct TonePlayer;

#[cfg(not(windows))]
impl TonePlayer {
    pub fn stop(&mut self) {}
    pub fn is_finished(&self) -> bool {
        true
    }
    pub fn take_error(&self) -> Option<String> {
        None
    }
}

#[cfg(not(windows))]
pub fn list_output_devices() -> Result<Vec<AudioEndpoint>, String> {
    Err("Core Audio requires Windows.".into())
}

#[cfg(not(windows))]
pub fn list_input_devices() -> Result<Vec<AudioEndpoint>, String> {
    Err("Core Audio requires Windows.".into())
}

#[cfg(not(windows))]
pub fn get_device_volume(_device_id: &str) -> Result<f32, String> {
    Err("Core Audio requires Windows.".into())
}

#[cfg(not(windows))]
pub fn set_device_volume(_device_id: &str, _scalar: f32) -> Result<(), String> {
    Err("Core Audio requires Windows.".into())
}

#[cfg(not(windows))]
pub fn get_device_mute(_device_id: &str) -> Result<bool, String> {
    Err("Core Audio requires Windows.".into())
}

#[cfg(not(windows))]
pub fn set_device_mute(_device_id: &str, _muted: bool) -> Result<(), String> {
    Err("Core Audio requires Windows.".into())
}

#[cfg(not(windows))]
pub fn play_test_tone(
    _device_id: Option<&str>,
    _frequency_hz: f32,
    _volume: f32,
    _left: bool,
    _right: bool,
    _duration_secs: f32,
) -> Result<TonePlayer, String> {
    Err("WASAPI test tone requires Windows.".into())
}
