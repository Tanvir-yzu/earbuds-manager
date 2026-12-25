/// Generates a 16-bit PCM stereo WAV test tone in memory.
///
/// `amplitude` is the peak level in the range `0.0..=1.0`.
pub fn build_tone_wav(frequency_hz: f32, duration_secs: f32, amplitude: f32, left: bool, right: bool) -> Vec<u8> {
    const SAMPLE_RATE: u32 = 44_100;
    const CHANNELS: u16 = 2;
    const BITS_PER_SAMPLE: u16 = 16;

    let sample_count = (SAMPLE_RATE as f32 * duration_secs.max(0.0)) as usize;
    let fade_samples = (SAMPLE_RATE as f32 * 0.015) as usize; // 15 ms fade in/out
    let amplitude = amplitude.clamp(0.0, 1.0);
    let left_gain = if left { amplitude } else { 0.0 };
    let right_gain = if right { amplitude } else { 0.0 };

    let data_len = sample_count * CHANNELS as usize * (BITS_PER_SAMPLE / 8) as usize;
    let mut wav = Vec::with_capacity(44 + data_len);

    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&((36 + data_len) as u32).to_le_bytes());
    wav.extend_from_slice(b"WAVE");
    wav.extend_from_slice(b"fmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&CHANNELS.to_le_bytes());
    wav.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    let byte_rate = SAMPLE_RATE * CHANNELS as u32 * (BITS_PER_SAMPLE / 8) as u32;
    wav.extend_from_slice(&byte_rate.to_le_bytes());
    let block_align = CHANNELS * (BITS_PER_SAMPLE / 8);
    wav.extend_from_slice(&block_align.to_le_bytes());
    wav.extend_from_slice(&BITS_PER_SAMPLE.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&(data_len as u32).to_le_bytes());

    for index in 0..sample_count {
        let fade = if index < fade_samples {
            index as f32 / fade_samples as f32
        } else if index >= sample_count.saturating_sub(fade_samples) {
            (sample_count - 1 - index) as f32 / fade_samples as f32
        } else {
            1.0
        };

        let phase = std::f32::consts::TAU * frequency_hz * index as f32 / SAMPLE_RATE as f32;
        let sample = phase.sin() * fade;

        for gain in [left_gain, right_gain] {
            let value = (sample * gain * i16::MAX as f32) as i16;
            wav.extend_from_slice(&value.to_le_bytes());
        }
    }

    wav
}

#[cfg(windows)]
pub fn play_wav(wav: &[u8]) -> bool {
    use windows::core::PCWSTR;
    use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};

    // SND_MEMORY requires the caller to keep `wav` alive until playback finishes.
    let sound = PCWSTR(wav.as_ptr() as *const u16);
    unsafe {
        PlaySoundW(sound, None, SND_MEMORY | SND_ASYNC | SND_NODEFAULT).as_bool()
    }
}

#[cfg(not(windows))]
pub fn play_wav(_wav: &[u8]) -> bool {
    false
}

#[cfg(windows)]
pub fn stop() {
    use windows::core::PCWSTR;
    use windows::Win32::Media::Audio::{PlaySoundW, SND_PURGE};

    unsafe {
        let _ = PlaySoundW(PCWSTR::null(), None, SND_PURGE);
    }
}

#[cfg(not(windows))]
pub fn stop() {}
