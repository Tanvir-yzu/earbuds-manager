use eframe::egui::{self, Color32, CornerRadius, Margin, Stroke, Visuals};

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
        let mut style = (*ctx.style()).clone();
        let mut visuals = match self {
            Self::Dark => dark_visuals(),
            Self::Light => light_visuals(),
        };

        for widget in [
            &mut visuals.widgets.inactive,
            &mut visuals.widgets.hovered,
            &mut visuals.widgets.active,
            &mut visuals.widgets.open,
        ] {
            widget.corner_radius = CornerRadius::same(9);
            widget.expansion = 0.0;
        }
        visuals.widgets.noninteractive.corner_radius = CornerRadius::same(10);
        visuals.window_corner_radius = CornerRadius::same(14);
        visuals.menu_corner_radius = CornerRadius::same(10);

        style.visuals = visuals;
        style.spacing.item_spacing = egui::vec2(10.0, 8.0);
        style.spacing.button_padding = egui::vec2(14.0, 7.0);
        style.spacing.interact_size.y = 30.0;
        style.spacing.window_margin = Margin::same(12);

        ctx.set_style(style);
    }
}

pub fn muted_text_color(dark_mode: bool) -> Color32 {
    if dark_mode {
        Color32::from_rgb(148, 163, 184)
    } else {
        Color32::from_rgb(100, 112, 130)
    }
}

pub fn accent_color(dark_mode: bool) -> Color32 {
    if dark_mode {
        Color32::from_rgb(96, 150, 255)
    } else {
        Color32::from_rgb(59, 111, 224)
    }
}

pub fn success_color(dark_mode: bool) -> Color32 {
    if dark_mode {
        Color32::from_rgb(74, 222, 128)
    } else {
        Color32::from_rgb(22, 163, 74)
    }
}

fn dark_visuals() -> Visuals {
    let mut visuals = Visuals::dark();
    let text = Color32::from_rgb(226, 232, 240);
    let border = Color32::from_rgb(40, 48, 62);
    let accent = accent_color(true);

    visuals.override_text_color = Some(text);
    visuals.panel_fill = Color32::from_rgb(14, 17, 23);
    visuals.window_fill = Color32::from_rgb(19, 23, 32);
    visuals.faint_bg_color = Color32::from_rgb(22, 27, 37);
    visuals.extreme_bg_color = Color32::from_rgb(11, 14, 20);
    visuals.window_stroke = Stroke::new(1.0_f32, border);
    visuals.selection.bg_fill = Color32::from_rgb(34, 52, 86);
    visuals.selection.stroke = Stroke::new(1.0_f32, Color32::from_rgb(158, 194, 255));
    visuals.hyperlink_color = accent;

    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, border);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, text);

    visuals.widgets.inactive.bg_fill = Color32::from_rgb(27, 33, 44);
    visuals.widgets.inactive.weak_bg_fill = Color32::from_rgb(27, 33, 44);
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(45, 54, 70));
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(203, 213, 225));

    visuals.widgets.hovered.bg_fill = Color32::from_rgb(36, 45, 60);
    visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(36, 45, 60);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(72, 92, 126));
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(241, 245, 249));

    visuals.widgets.active.bg_fill = Color32::from_rgb(42, 54, 74);
    visuals.widgets.active.weak_bg_fill = Color32::from_rgb(42, 54, 74);
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, accent);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);

    visuals.widgets.open = visuals.widgets.hovered;
    visuals
}

fn light_visuals() -> Visuals {
    let mut visuals = Visuals::light();
    let text = Color32::from_rgb(26, 32, 44);
    let border = Color32::from_rgb(214, 221, 232);
    let accent = accent_color(false);

    visuals.override_text_color = Some(text);
    visuals.panel_fill = Color32::from_rgb(244, 246, 251);
    visuals.window_fill = Color32::WHITE;
    visuals.faint_bg_color = Color32::WHITE;
    visuals.extreme_bg_color = Color32::from_rgb(238, 241, 247);
    visuals.window_stroke = Stroke::new(1.0_f32, border);
    visuals.selection.bg_fill = Color32::from_rgb(219, 232, 255);
    visuals.selection.stroke = Stroke::new(1.0_f32, Color32::from_rgb(30, 64, 175));
    visuals.hyperlink_color = accent;

    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, border);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, text);

    visuals.widgets.inactive.bg_fill = Color32::from_rgb(236, 241, 248);
    visuals.widgets.inactive.weak_bg_fill = Color32::from_rgb(236, 241, 248);
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, border);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(51, 65, 85));

    visuals.widgets.hovered.bg_fill = Color32::from_rgb(226, 233, 243);
    visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(226, 233, 243);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(170, 184, 205));
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, text);

    visuals.widgets.active.bg_fill = Color32::from_rgb(214, 225, 241);
    visuals.widgets.active.weak_bg_fill = Color32::from_rgb(214, 225, 241);
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, accent);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, text);

    visuals.widgets.open = visuals.widgets.hovered;
    visuals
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

        fonts.font_data.insert(
            name.to_owned(),
            std::sync::Arc::new(egui::FontData::from_owned(bytes)),
        );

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
