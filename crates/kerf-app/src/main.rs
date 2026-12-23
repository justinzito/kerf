//! Kerf desktop app.

mod annotate;
mod app;
mod camera;
mod icons;
mod input_box;
mod live;
mod measure;
#[cfg(target_os = "macos")]
mod macos;
mod prims;
mod render;
mod scene;
mod theme;
mod tools;
mod widgets;

use eframe::egui;

fn main() -> eframe::Result {
    let path = std::env::args().nth(1).map(std::path::PathBuf::from);
    #[cfg(target_os = "macos")]
    macos::stay_awake();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Kerf")
            .with_inner_size([1440.0, 900.0])
            .with_min_inner_size([720.0, 480.0])
            .with_fullsize_content_view(true)
            .with_title_shown(false)
            .with_titlebar_shown(false),
        renderer: eframe::Renderer::Wgpu,
        ..Default::default()
    };
    eframe::run_native("Kerf", options, Box::new(move |cc| Ok(Box::new(app::KerfApp::new(cc, path)?))))
}
