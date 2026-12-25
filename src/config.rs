//! Configuration persistence stored as a small key=value file in `%APPDATA%`.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq)]
pub struct AppConfig {
    pub dark_theme: bool,
    pub volume_percent: f32,
    pub muted: bool,
    pub microphone_percent: f32,
    pub microphone_muted: bool,
    pub render_device_id: Option<String>,
    pub capture_device_id: Option<String>,
    pub low_battery_threshold: u8,
    pub notifications: bool,
    pub startup: bool,
    pub test_tone_frequency: f32,
    pub eq_preset: String,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            dark_theme: true,
            volume_percent: 70.0,
            muted: false,
            microphone_percent: 80.0,
            microphone_muted: false,
            render_device_id: None,
            capture_device_id: None,
            low_battery_threshold: 20,
            notifications: true,
            startup: false,
            test_tone_frequency: 440.0,
            eq_preset: "Balanced".into(),
        }
    }
}

impl AppConfig {
    pub fn load() -> Self {
        Self::load_from(&Self::default_path())
    }

    pub fn load_from(path: &Path) -> Self {
        let mut config = Self::default();
        if let Ok(text) = fs::read_to_string(path) {
            config.apply_text(&text);
        }
        config
    }

    pub fn save(&self) -> io::Result<()> {
        self.save_to(&Self::default_path())
    }

    pub fn save_to(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }

        let render_id = self.render_device_id.as_deref().unwrap_or("");
        let capture_id = self.capture_device_id.as_deref().unwrap_or("");
        let text = format!(
            "dark_theme={}\nvolume_percent={}\nmuted={}\nmicrophone_percent={}\nmicrophone_muted={}\nrender_device_id={}\ncapture_device_id={}\nlow_battery_threshold={}\nnotifications={}\nstartup={}\ntest_tone_frequency={}\neq_preset={}\n",
            self.dark_theme,
            self.volume_percent,
            self.muted,
            self.microphone_percent,
            self.microphone_muted,
            render_id,
            capture_id,
            self.low_battery_threshold,
            self.notifications,
            self.startup,
            self.test_tone_frequency,
            self.eq_preset,
        );

        let temp_path = path.with_extension("tmp");
        fs::write(&temp_path, text)?;
        fs::rename(&temp_path, path)
    }

    pub fn apply_text(&mut self, text: &str) {
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let key = key.trim();
            let value = value.trim();

            match key {
                "dark_theme" => {
                    if let Ok(parsed) = value.parse() {
                        self.dark_theme = parsed;
                    }
                }
                "volume_percent" => {
                    if let Ok(parsed) = value.parse::<f32>() {
                        self.volume_percent = parsed.clamp(0.0, 100.0);
                    }
                }
                "muted" => {
                    if let Ok(parsed) = value.parse() {
                        self.muted = parsed;
                    }
                }
                "microphone_percent" => {
                    if let Ok(parsed) = value.parse::<f32>() {
                        self.microphone_percent = parsed.clamp(0.0, 100.0);
                    }
                }
                "microphone_muted" => {
                    if let Ok(parsed) = value.parse() {
                        self.microphone_muted = parsed;
                    }
                }
                "render_device_id" => {
                    self.render_device_id = if value.is_empty() {
                        None
                    } else {
                        Some(value.to_string())
                    };
                }
                "capture_device_id" => {
                    self.capture_device_id = if value.is_empty() {
                        None
                    } else {
                        Some(value.to_string())
                    };
                }
                "low_battery_threshold" => {
                    if let Ok(parsed) = value.parse::<u8>() {
                        self.low_battery_threshold = parsed.min(100);
                    }
                }
                "notifications" => {
                    if let Ok(parsed) = value.parse() {
                        self.notifications = parsed;
                    }
                }
                "startup" => {
                    if let Ok(parsed) = value.parse() {
                        self.startup = parsed;
                    }
                }
                "test_tone_frequency" => {
                    if let Ok(parsed) = value.parse::<f32>() {
                        self.test_tone_frequency = parsed.clamp(100.0, 4000.0);
                    }
                }
                "eq_preset" if !value.is_empty() => {
                    self.eq_preset = value.to_string();
                }
                _ => {}
            }
        }
    }

    pub fn default_path() -> PathBuf {
        app_data_dir().join("config.ini")
    }
}

pub fn app_data_dir() -> PathBuf {
    std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("EarbudsManager")
}

/// Enables or disables launching the app with Windows via the per-user Run key.
#[cfg(windows)]
pub fn set_startup_enabled(enabled: bool) -> Result<(), String> {
    const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
    const VALUE_NAME: &str = "EarbudsManager";

    if enabled {
        let exe = std::env::current_exe()
            .map_err(|error| format!("Could not locate executable: {error}"))?;
        let status = std::process::Command::new("reg")
            .args([
                "add",
                RUN_KEY,
                "/v",
                VALUE_NAME,
                "/t",
                "REG_SZ",
                "/d",
                &exe.to_string_lossy(),
                "/f",
            ])
            .status()
            .map_err(|error| format!("Could not update Windows startup settings: {error}"))?;
        if status.success() {
            Ok(())
        } else {
            Err("Windows rejected the startup registry update.".into())
        }
    } else {
        let output = std::process::Command::new("reg")
            .args(["delete", RUN_KEY, "/v", VALUE_NAME, "/f"])
            .output()
            .map_err(|error| format!("Could not update Windows startup settings: {error}"))?;
        // Deleting a missing value returns a non-zero code; treat it as success.
        if output.status.success()
            || String::from_utf8_lossy(&output.stderr).contains("unable to find")
        {
            Ok(())
        } else {
            Err("Windows rejected the startup registry update.".into())
        }
    }
}

#[cfg(not(windows))]
pub fn set_startup_enabled(_enabled: bool) -> Result<(), String> {
    Err("Startup registration requires Windows.".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_config_path(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("earbuds-manager-test-{name}-{nanos}.ini"))
    }

    #[test]
    fn defaults_are_sane() {
        let config = AppConfig::default();
        assert!(config.dark_theme);
        assert_eq!(config.volume_percent, 70.0);
        assert_eq!(config.low_battery_threshold, 20);
        assert_eq!(config.render_device_id, None);
    }

    #[test]
    fn save_and_load_roundtrip() {
        let path = temp_config_path("roundtrip");
        let config = AppConfig {
            dark_theme: false,
            volume_percent: 42.0,
            muted: true,
            render_device_id: Some("{0.0.0.00000000}.{abc}".into()),
            capture_device_id: Some("{0.0.1.00000000}.{def}".into()),
            low_battery_threshold: 15,
            test_tone_frequency: 880.0,
            eq_preset: "Vocal".into(),
            ..AppConfig::default()
        };

        config.save_to(&path).unwrap();
        let loaded = AppConfig::load_from(&path);
        assert_eq!(loaded, config);
        let _ = fs::remove_file(path);
    }

    #[test]
    fn malformed_lines_and_out_of_range_values_are_safe() {
        let mut config = AppConfig::default();
        config.apply_text(
            "volume_percent=999\nlow_battery_threshold=250\nbroken\nunknown=1\n# comment\neq_preset=\n",
        );
        assert_eq!(config.volume_percent, 100.0);
        assert_eq!(config.low_battery_threshold, 100);
        assert_eq!(config.eq_preset, "Balanced");
    }
}
