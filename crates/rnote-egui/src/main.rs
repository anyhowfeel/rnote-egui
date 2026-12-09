#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod canvas;
mod clipboard;
mod collab_controller;
mod demo;
mod diagram_controller;
mod document;
mod engine_actions;
mod engine_document;
mod enrollment;
mod input;
mod io;
mod job;
mod keyboard;
mod panels;
mod recognition;
mod theme;
mod widgets;

use eframe::egui;
use tracing_subscriber::EnvFilter;

fn main() -> eframe::Result {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("warn,rnote=info")),
        )
        .init();
    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        viewport: egui::ViewportBuilder::default()
            .with_title("Rnote")
            .with_app_id("com.github.flxzt.rnote")
            .with_icon(
                eframe::icon_data::from_png_bytes(include_bytes!("../data/icons/rnote-256.png"))
                    .expect("the bundled icon is a valid png"),
            )
            .with_inner_size([1280.0, 820.0])
            .with_min_inner_size([530.0, 460.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Rnote",
        options,
        Box::new(|cc| Ok(Box::new(app::RnoteApp::new(cc)?))),
    )
}
