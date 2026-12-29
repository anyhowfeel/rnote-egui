#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod clipboard;
mod collab_controller;
mod demo;
mod diagram_controller;
mod document;
mod engine_actions;
mod enrollment;
mod handwriting;
mod inktex;
mod io;
mod models;
mod panels;
mod recognition;
mod theme;
mod widgets;
mod workspace;

use eframe::egui;
use rnote_canvas::{canvas, engine_document, input, job, keyboard};
use tracing_subscriber::EnvFilter;

fn main() -> anyhow::Result<()> {
    match std::env::args().nth(1).as_deref() {
        Some(inktex::ARGUMENT) => return inktex::serve(),
        Some(handwriting::ARGUMENT) => return handwriting::serve(),
        _ => {}
    }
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
            .with_icon(theme::window_icon(egui::Theme::Light))
            .with_inner_size([1280.0, 820.0])
            .with_min_inner_size([panels::menus::MainHeader::MIN_WIDTH, 460.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Rnote",
        options,
        Box::new(|cc| Ok(Box::new(app::RnoteApp::new(cc)?))),
    )?;
    Ok(())
}
