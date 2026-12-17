<div align="center">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="./crates/rnote-egui/data/icons/scalable/apps/rnote-dark.svg">
  <img src="./crates/rnote-egui/data/icons/scalable/apps/rnote.svg" width="104" alt="Rnote logo">
</picture>

# Rnote

### A sketchbook for notes, diagrams and PDF markup

Write by hand, add typeset equations and sketch diagrams on the same canvas.

<a href="https://github.com/anyhowfeel/rnote-egui/releases"><strong>Download for Windows or Arch Linux</strong></a>

<br><br>

<a href="./misc/assets/rnote-features.svg"><img src="./misc/assets/rnote-features.svg" width="100%" alt="Rnote examples showing handwriting to LaTeX and text, hold-to-snap shapes, diagrams, dashed strokes, live cursors and PDF markup"></a>

<sub>Illustrative examples. Handwriting recognition requires a <a href="#handwriting-recognition">separate recognizer</a>.</sub>
</div>

> This is an unofficial fork maintained separately from the original Rnote project. It is not affiliated with or endorsed by the upstream authors. Visit [the original Rnote website](https://rnote.flxzt.net/) for the upstream project.

## What this fork adds

This fork uses an egui interface built on eframe and wgpu.

- **PDF editor** — annotate vector PDF pages, then add, duplicate or remove pages.
- **Configurable pens** — solid, dashed and dotted strokes, textured drawing and a highlighter with optional non-stacking opacity.
- **Diagrams** — place and edit shapes, connect nodes, and label connectors.
- **Draw together** — [encrypted peer-to-peer sessions](server/SECURITY.md#live-collaboration) with host approval, optional device keys and live cursors.
- **Share a workspace** — host the [Rust server](server/README.md) directly or with Docker. The updated client encrypts document contents before upload. Folder and file names stay visible.
- **Insert LaTeX** — write a formula directly in text mode, with a live preview.
- **Windows x64 installer** and an Arch Linux package.

The app also includes Rnote's vector drawing, pressure-sensitive stylus, infinite canvas, selection, PDF and image import, and export to SVG, PDF, Xopp, PNG and JPEG.

### Handwriting recognition

Formula recognition uses [InkTeX v2 by Wosca](https://github.com/Wosca/inktex/releases/tag/v0.2.0-models). Text and formula recognition are optional. Enabling either feature starts downloading its model. Recognition currently needs a separate executable configured in Settings. That program performs inference and reports which devices it supports. Rnote does not yet include a built-in runner, so automatic GPU, NPU and CPU selection is not ready to use out of the box. See [model credits and licences](THIRD_PARTY_NOTICES.md).

## Download

Get the latest Windows installer or Arch package from [Releases](https://github.com/anyhowfeel/rnote-egui/releases).

The Windows installer is unsigned, so SmartScreen may show a warning.

## Build

```sh
cargo build --release -p rnote-egui --bin rnote
```

See [BUILDING.md](BUILDING.md) for platform requirements.

## Credits and licence

This fork is based on [Rnote](https://github.com/flxzt/rnote) by Felix Zwettler and its contributors. It is licensed under GPL-3.0-or-later. See [LICENSE](LICENSE), [AUTHORS](AUTHORS) and [third-party notices](THIRD_PARTY_NOTICES.md).

If you find this fork useful, please consider supporting the original author through [Liberapay](https://liberapay.com/flxzt/donate).
