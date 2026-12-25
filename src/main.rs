mod app;
mod audio;
mod battery;
mod config;
mod devices;
mod logging;
mod tasks;

use app::ui::EarbudsApp;

fn main() -> eframe::Result<()> {
    if let Some(path) = logging::init() {
        logging::info("app", format!("Log file: {}", path.display()));
    }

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
