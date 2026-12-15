<div align="center">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="./crates/rnote-egui/data/icons/scalable/apps/rnote-dark.svg">
  <img src="./crates/rnote-egui/data/icons/scalable/apps/rnote.svg" width="104" alt="Rnote logo">
</picture>

# Rnote

### A sketchbook for notes, diagrams and PDF markup

An independent egui-based fork of [Rnote](https://github.com/flxzt/rnote), with tools for drawing, annotating and sharing ideas.

<a href="https://github.com/anyhowfeel/rnote-egui/releases"><strong>Download for Windows or Arch Linux</strong></a>

<br><br>

<img src="./misc/assets/rnote-showcase.svg" alt="Illustration of Rnote's pen toolbar, a marked-up PDF page and a connected diagram" width="100%">

<sub>Illustration of the app's PDF, pen and diagram workflows.</sub>
</div>

> This is an unofficial fork maintained separately from the original Rnote project. It is not affiliated with or endorsed by the upstream authors. Visit [the original Rnote website](https://rnote.flxzt.net/) for the upstream project.

## What this fork adds

- **PDF editor** — annotate vector PDF pages, then add, duplicate or remove pages.
- **Configurable pens** — solid, dashed and dotted strokes, textured drawing and a highlighter with optional non-stacking opacity.
- **Diagrams** — place and edit shapes, connect nodes, and label connectors.
- **Share a workspace** — browse shared folders and documents on your own server. Live collaboration between editors is available through peer-to-peer sessions.
- **Insert LaTeX** — write a formula directly in text mode, with a live preview.
- **Windows x64 installer** and an Arch Linux package.

The app also includes Rnote's vector drawing, pressure-sensitive stylus, infinite canvas, selection, PDF and image import, and export to SVG, PDF, Xopp, PNG and JPEG.

### Handwriting recognition

Text and formula recognition are optional. Enabling either feature starts downloading its model. Recognition currently needs a separate executable configured in Settings. That program performs inference and reports which devices it supports. Rnote does not yet include a built-in runner, so automatic GPU, NPU and CPU selection is not ready to use out of the box. See [model credits and licences](THIRD_PARTY_NOTICES.md).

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
