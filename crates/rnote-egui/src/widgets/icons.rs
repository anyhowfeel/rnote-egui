//! Icon registry: every SVG icon of the application, embedded in the binary and rasterized on
//! demand through an egui image loader for the `icon://<name>` uri scheme.
//!
//! Symbolic icons (`*-symbolic`) are rasterized as white alpha masks, so they take the color of
//! the `tint` applied by [`icon`].

use eframe::egui::{
    self, ColorImage, Context, Image, Ui, Vec2,
    load::{ImageLoadResult, ImageLoader, ImagePoll, LoadError, SizeHint},
};
use include_dir::{Dir, include_dir};
use resvg::{tiny_skia, usvg};
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};

static ICON_DIR: Dir<'static> = include_dir!("$CARGO_MANIFEST_DIR/data/icons");

static ICONS: LazyLock<HashMap<&'static str, &'static [u8]>> = LazyLock::new(|| {
    let mut icons = HashMap::new();
    collect_svgs(&ICON_DIR, &mut icons);
    icons
});

const URI_SCHEME: &str = "icon://";
const SYMBOLIC_SUFFIX: &str = "-symbolic";

fn collect_svgs(dir: &'static Dir<'static>, icons: &mut HashMap<&'static str, &'static [u8]>) {
    for file in dir.files() {
        let path = file.path();
        if path.extension().is_some_and(|ext| ext == "svg")
            && let Some(name) = path.file_stem().and_then(|s| s.to_str())
        {
            icons.insert(name, file.contents());
        }
    }
    for sub in dir.dirs() {
        collect_svgs(sub, icons);
    }
}

#[cfg(test)]
pub fn exists(name: &str) -> bool {
    ICONS.contains_key(name)
}

pub fn is_symbolic(name: &str) -> bool {
    name.ends_with(SYMBOLIC_SUFFIX)
}

pub fn install(ctx: &Context) {
    ctx.add_image_loader(Arc::new(IconLoader::default()));
}

/// The icon `name` at `size` points, tinted with the current text color when symbolic.
pub fn icon(ui: &Ui, name: &str, size: f32) -> Image<'static> {
    let image = Image::new(format!("{URI_SCHEME}{name}")).fit_to_exact_size(Vec2::splat(size));
    if is_symbolic(name) {
        image.tint(ui.visuals().text_color())
    } else {
        image
    }
}

/// Returns a cached premultiplied white alpha mask of icon `name` at `size_px` physical pixels,
/// suitable for destination-inverting (`1 - dst`) overlays such as the canvas cursor.
pub fn mask_texture(name: &str, size_px: u32) -> Option<rnote_frame::Texture> {
    static CACHE: LazyLock<Mutex<HashMap<(String, u32), rnote_frame::Texture>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));
    let key = (name.to_owned(), size_px);
    if let Some(tex) = CACHE.lock().unwrap().get(&key) {
        return Some(tex.clone());
    }
    let svg = ICONS.get(name)?;
    let image = rasterize(svg, SizeHint::Width(size_px), true).ok()?;
    let [w, h] = image.resolution();
    let pixels: Vec<u8> = image.pixels().iter().flat_map(|c| c.to_array()).collect();
    let tex = rnote_frame::Texture::new(w as u32, h as u32, std::sync::Arc::from(pixels));
    CACHE.lock().unwrap().insert(key, tex.clone());
    Some(tex)
}

pub const SIZE_SMALL: f32 = 16.0;
pub const SIZE_LARGE: f32 = 22.0;

/// Edge length of an Adwaita image button.
pub const BUTTON_SIZE: f32 = 34.0;

fn add_flat(ui: &mut Ui, name: &str, size: f32, selected: bool, min_size: Vec2) -> egui::Response {
    ui.scope(|ui| {
        ui.spacing_mut().button_padding = Vec2::ZERO;
        ui.add(
            egui::Button::image(icon(ui, name, size))
                .frame_when_inactive(selected)
                .selected(selected)
                .min_size(min_size),
        )
    })
    .inner
}

/// A flat icon button with a tooltip.
pub fn button(ui: &mut Ui, name: &str, tooltip: &str) -> egui::Response {
    add_flat(ui, name, SIZE_SMALL, false, Vec2::splat(BUTTON_SIZE)).on_hover_text(tooltip)
}

/// A flat icon toggle button.
pub fn toggle(ui: &mut Ui, active: &mut bool, name: &str, tooltip: &str) -> egui::Response {
    let mut response =
        add_flat(ui, name, SIZE_SMALL, *active, Vec2::splat(BUTTON_SIZE)).on_hover_text(tooltip);
    if response.clicked() {
        *active = !*active;
        response.mark_changed();
    }
    response
}

/// A flat icon button opening a menu popover.
pub fn menu_button(
    ui: &mut Ui,
    name: &str,
    tooltip: &str,
    add_contents: impl FnOnce(&mut Ui),
) -> egui::Response {
    let button =
        add_flat(ui, name, SIZE_SMALL, false, Vec2::splat(BUTTON_SIZE)).on_hover_text(tooltip);
    egui::Popup::menu(&button).show(|ui| {
        ui.set_width(240.0);
        add_contents(ui);
    });
    button
}

/// An icon toggle button that sets `current` to `value` when clicked.
pub fn selectable<T: PartialEq>(
    ui: &mut Ui,
    current: &mut T,
    value: T,
    name: &str,
    tooltip: &str,
) -> egui::Response {
    let selected = *current == value;
    let mut response =
        add_flat(ui, name, SIZE_LARGE, selected, Vec2::splat(BUTTON_SIZE)).on_hover_text(tooltip);
    if response.clicked() && !selected {
        *current = value;
        response.mark_changed();
    }
    response
}

#[derive(Default)]
struct IconLoader {
    cache: Mutex<HashMap<(String, SizeHint), Arc<ColorImage>>>,
}

impl ImageLoader for IconLoader {
    fn id(&self) -> &str {
        concat!(module_path!(), "::IconLoader")
    }

    fn load(&self, _ctx: &Context, uri: &str, size_hint: SizeHint) -> ImageLoadResult {
        let Some(name) = uri.strip_prefix(URI_SCHEME) else {
            return Err(LoadError::NotSupported);
        };
        let key = (name.to_owned(), size_hint);
        if let Some(image) = self.cache.lock().unwrap().get(&key) {
            return Ok(ImagePoll::Ready {
                image: Arc::clone(image),
            });
        }
        let svg = ICONS
            .get(name)
            .ok_or_else(|| LoadError::Loading(format!("unknown icon `{name}`")))?;
        let image =
            Arc::new(rasterize(svg, size_hint, is_symbolic(name)).map_err(LoadError::Loading)?);
        self.cache.lock().unwrap().insert(key, Arc::clone(&image));
        Ok(ImagePoll::Ready { image })
    }

    fn forget(&self, uri: &str) {
        if let Some(name) = uri.strip_prefix(URI_SCHEME) {
            self.cache.lock().unwrap().retain(|(n, _), _| n != name);
        }
    }

    fn forget_all(&self) {
        self.cache.lock().unwrap().clear();
    }

    fn byte_size(&self) -> usize {
        self.cache
            .lock()
            .unwrap()
            .values()
            .map(|image| image.pixels().len() * 4)
            .sum()
    }
}

fn pixel_size(source: Vec2, hint: SizeHint) -> Vec2 {
    match hint {
        SizeHint::Scale(scale) => source * scale.0,
        SizeHint::Width(w) => source * (w as f32 / source.x),
        SizeHint::Height(h) => source * (h as f32 / source.y),
        SizeHint::Size {
            width,
            height,
            maintain_aspect_ratio: true,
        } => source * (width as f32 / source.x).min(height as f32 / source.y),
        SizeHint::Size { width, height, .. } => Vec2::new(width as f32, height as f32),
    }
}

pub(crate) fn rasterize(svg: &[u8], hint: SizeHint, as_mask: bool) -> Result<ColorImage, String> {
    let tree = usvg::Tree::from_data(svg, &usvg::Options::default()).map_err(|e| e.to_string())?;
    let source = Vec2::new(tree.size().width(), tree.size().height());
    let size = pixel_size(source, hint).round().max(Vec2::splat(1.0));
    let mut pixmap = tiny_skia::Pixmap::new(size.x as u32, size.y as u32)
        .ok_or_else(|| format!("invalid icon pixmap size {size:?}"))?;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(size.x / source.x, size.y / source.y),
        &mut pixmap.as_mut(),
    );
    let mut data = pixmap.take();
    if as_mask {
        for px in data.chunks_exact_mut(4) {
            let alpha = px[3];
            px[..3].fill(alpha);
        }
    }
    Ok(
        ColorImage::from_rgba_premultiplied([size.x as usize, size.y as usize], &data)
            .with_source_size(source),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_contains_known_icons() {
        assert!(exists("pen-brush-symbolic"));
        assert!(exists("workspacelistentryicon-folder-symbolic"));
        assert!(exists("rnote"));
        assert!(!exists("does-not-exist"));
    }

    #[test]
    fn symbolic_icon_rasterizes_to_white_mask() {
        let image = rasterize(ICONS["pen-brush-symbolic"], SizeHint::Width(32), true).unwrap();
        assert_eq!(image.resolution(), [32, 32]);
        assert!(
            image
                .pixels()
                .iter()
                .all(|c| c.r() == c.a() && c.g() == c.a() && c.b() == c.a())
        );
        assert!(image.pixels().iter().any(|c| c.a() > 0));
    }

    #[test]
    fn size_hint_keeps_aspect_ratio() {
        let source = Vec2::new(16.0, 8.0);
        assert_eq!(
            pixel_size(source, SizeHint::Height(16)),
            Vec2::new(32.0, 16.0)
        );
        let hint = SizeHint::Size {
            width: 64,
            height: 64,
            maintain_aspect_ratio: true,
        };
        assert_eq!(pixel_size(source, hint), Vec2::new(64.0, 32.0));
    }

    #[test]
    fn the_pan_cursor_loads_in_its_own_colours() {
        assert!(exists("pan-grabbing") && !is_symbolic("pan-grabbing"));
        let svg = ICONS["pan-grabbing"];
        assert!(rasterize(svg, SizeHint::Width(24), false).is_ok());
    }
}
