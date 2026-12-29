//! The drawing surface of Rnote for egui.
//!
//! A [`Surface`] is an Rnote engine which is drawn on and shown in an egui [`Ui`](eframe::egui::Ui)
//! with the stylus, touch and mouse input of the platform. The Rnote application is built on it,
//! and so can be anything which needs to write ink the way Rnote does, from a note taking window
//! to a form which asks for handwriting.

pub mod canvas;
pub mod engine_document;
pub mod input;
pub mod job;
pub mod keyboard;
mod surface;

pub use surface::Surface;
