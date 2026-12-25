mod app;
mod audio_test;
mod battery;
mod devices;

use app::ui::EarbudsApp;

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_inner_size([1200.0, 780.0])
            .with_min_inner_size([900.0, 600.0])
            .with_title("Earbuds Manager"),
        ..Default::default()
    };

    eframe::run_native(
        "Earbuds Manager",
        options,
        Box::new(|cc| Ok(Box::new(EarbudsApp::new(cc)))),
    )
}
