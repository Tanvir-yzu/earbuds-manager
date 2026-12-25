//! Pure test-tone signal generation shared by the WASAPI renderer and tests.

use std::f32::consts::TAU;

#[derive(Clone, Copy, Debug)]
pub struct ToneSpec {
    pub frequency_hz: f32,
    pub gain: f32,
    pub left: bool,
    pub right: bool,
    pub sample_rate: f32,
    pub total_frames: u64,
    pub fade_frames: u64,
}

impl ToneSpec {
    pub fn new(
        frequency_hz: f32,
        duration_secs: f32,
        amplitude: f32,
        left: bool,
        right: bool,
        sample_rate: f32,
    ) -> Self {
        let sample_rate = sample_rate.max(1.0);
        let total_frames = (sample_rate * duration_secs.max(0.0)) as u64;
        let fade_frames = ((sample_rate * 0.015) as u64).min(total_frames / 2);
        Self {
            frequency_hz,
            gain: amplitude.clamp(0.0, 1.0),
            left,
            right,
            sample_rate,
            total_frames,
            fade_frames,
        }
    }

    /// Linear fade-in / fade-out envelope in `0.0..=1.0` to avoid clicks.
    pub fn envelope(&self, frame: u64) -> f32 {
        if self.fade_frames == 0 {
            return 1.0;
        }
        if frame < self.fade_frames {
            frame as f32 / self.fade_frames as f32
        } else if frame + self.fade_frames >= self.total_frames {
            self.total_frames.saturating_sub(1 + frame) as f32 / self.fade_frames as f32
        } else {
            1.0
        }
    }

    /// Mono signal value in `-1.0..=1.0` (before per-channel gain).
    pub fn sample(&self, frame: u64) -> f32 {
        let phase = TAU * self.frequency_hz * frame as f32 / self.sample_rate;
        phase.sin() * self.envelope(frame)
    }

    /// Amount of signal routed to a channel: 0.0 when that channel is silent.
    pub fn channel_gain(&self, channel: usize, channels: usize) -> f32 {
        if channels <= 1 {
            if self.left || self.right {
                self.gain
            } else {
                0.0
            }
        } else {
            match channel {
                0 if self.left => self.gain,
                1 if self.right => self.gain,
                _ => 0.0,
            }
        }
    }

    /// Final per-channel sample value in `-1.0..=1.0`.
    pub fn channel_sample(&self, frame: u64, channel: usize, channels: usize) -> f32 {
        (self.sample(frame) * self.channel_gain(channel, channels)).clamp(-1.0, 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn envelope_fades_in_and_out_and_reaches_full_level() {
        let spec = ToneSpec::new(440.0, 1.0, 0.5, true, true, 1000.0);
        assert_eq!(spec.envelope(0), 0.0);
        assert!(spec.envelope(7) > 0.0 && spec.envelope(7) < 1.0);
        assert_eq!(spec.envelope(500), 1.0);
        assert_eq!(spec.envelope(spec.total_frames - 1), 0.0);
    }

    #[test]
    fn channel_routing_respects_left_and_right_flags() {
        let left_only = ToneSpec::new(440.0, 0.1, 0.5, true, false, 44_100.0);
        assert_eq!(left_only.channel_gain(0, 2), 0.5);
        assert_eq!(left_only.channel_gain(1, 2), 0.0);

        let right_only = ToneSpec::new(440.0, 0.1, 0.5, false, true, 44_100.0);
        assert_eq!(right_only.channel_gain(0, 2), 0.0);
        assert_eq!(right_only.channel_gain(1, 2), 0.5);

        let both = ToneSpec::new(440.0, 0.1, 0.5, true, true, 44_100.0);
        assert_eq!(both.channel_gain(0, 2), 0.5);
        assert_eq!(both.channel_gain(1, 2), 0.5);
    }

    #[test]
    fn silence_when_no_channel_selected_or_zero_gain() {
        let none = ToneSpec::new(440.0, 0.1, 0.5, false, false, 44_100.0);
        assert_eq!(none.channel_gain(0, 2), 0.0);
        let zero = ToneSpec::new(440.0, 0.1, 0.0, true, true, 44_100.0);
        assert_eq!(zero.channel_sample(100, 0, 2), 0.0);
    }

    #[test]
    fn mono_device_plays_selected_tone() {
        let spec = ToneSpec::new(440.0, 0.1, 0.5, false, true, 44_100.0);
        assert_eq!(spec.channel_gain(0, 1), 0.5);
    }

    #[test]
    fn rendered_samples_stay_in_range() {
        let spec = ToneSpec::new(1000.0, 0.05, 1.0, true, true, 48_000.0);
        for frame in 0..spec.total_frames {
            for channel in 0..2 {
                let value = spec.channel_sample(frame, channel, 2);
                assert!((-1.0..=1.0).contains(&value));
            }
        }
    }
}
