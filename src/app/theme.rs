use eframe::egui;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum AppTheme {
    Dark,
    Light,
}

impl AppTheme {
    pub fn toggle(&mut self) {
        *self = match self {
            Self::Dark => Self::Light,
            Self::Light => Self::Dark,
        };
    }

    pub fn apply(self, ctx: &egui::Context) {
        match self {
            Self::Dark => ctx.set_visuals(egui::Visuals::dark()),
            Self::Light => ctx.set_visuals(egui::Visuals::light()),
        }
    }
}

/// Installs Windows system fonts as fallbacks so CJK device names and UI
/// symbols (▦ ◈ ♫ ◉ ≋ ▤ ⌘ ↻ ⚙ etc.) render instead of showing as boxes.
pub fn install_fallback_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();

    for (name, path) in [
        ("microsoft_yahei", r"C:\Windows\Fonts\msyh.ttc"),
        ("segoe_ui_symbol", r"C:\Windows\Fonts\seguisym.ttf"),
    ] {
        let Ok(bytes) = std::fs::read(path) else {
            continue;
        };

        fonts
            .font_data
            .insert(name.to_owned(), std::sync::Arc::new(egui::FontData::from_owned(bytes)));

        for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
            fonts
                .families
                .entry(family)
                .or_default()
                .push(name.to_owned());
        }
    }

    ctx.set_fonts(fonts);
}
