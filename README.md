<div align="center">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="./crates/rnote-egui/data/icons/scalable/apps/rnote-dark.svg">
  <img src="./crates/rnote-egui/data/icons/scalable/apps/rnote.svg" width="104" alt="Rnote logo">
</picture>

# Rnote

### A sketchbook for notes, art, diagrams and PDF markup

<a href="https://github.com/anyhowfeel/rnote-egui/releases"><strong>Download for Windows or Arch Linux</strong></a>

<br><br>

<a href="./misc/assets/rnote-features.svg"><img src="./misc/assets/rnote-features.svg" width="100%" alt="Rnote examples showing handwriting to LaTeX and text, hold-to-snap shapes, artist mode, watercolor, scribble to erase, layers, diagrams, dashed strokes, live cursors and PDF markup"></a>

<sub>Illustrative examples. <a href="#handwriting-recognition">Handwriting recognition</a> is optional.</sub>
</div>

> This is an unofficial fork maintained separately from the original Rnote project. It is not affiliated with or endorsed by the upstream authors. Visit [the original Rnote website](https://rnote.flxzt.net/) for the upstream project.

## What this fork adds

- **Artist mode**: textured brushes, simulated watercolor, bucket fill, eyedropper, layers and paper. Switch with the palette button or `Ctrl+Shift+B`.
- **Notes**: scribble to erase, hold to snap shapes, dashed and dotted strokes, typed LaTeX with a live preview.
- **Formula recognition**: [InkTeX v4 by Wosca](https://github.com/Wosca/inktex/releases/tag/v0.7.0-inktex-v4) turns handwriting into LaTeX on your own computer. Click **Download Model** in Settings (206 MB, [non-commercial use only](THIRD_PARTY_NOTICES.md)).
- **PDF editor**: annotate pages, then add, duplicate or remove them.
- **Diagrams**: shapes, connectors and labels.
- **Draw together**: [encrypted peer-to-peer sessions](server/SECURITY.md#live-collaboration) with live cursors, or a [self-hosted workspace](server/README.md).

<a id="handwriting-recognition"></a>**Text recognition** works the same way: click **Download Model** under Text Recognition in Settings (a small PP-OCR model, 21 MB) and handwriting turns into typed text on your own computer. A separate recognizer program can still be chosen in Settings.

## Download

Get the latest Windows installer or Arch package from [Releases](https://github.com/anyhowfeel/rnote-egui/releases).

The Windows installer is unsigned, so SmartScreen may show a warning.

## Build

```sh
cargo build --release -p rnote-egui --bin rnote
```

See [BUILDING.md](BUILDING.md) for platform requirements.

## Contributing

Found a bug or missing something? [Open an issue](https://github.com/anyhowfeel/rnote-egui/issues/new/choose). To send code, read [CONTRIBUTING.md](CONTRIBUTING.md) first. Report security problems [privately](SECURITY.md).

## Credits and licence

This fork is based on [Rnote](https://github.com/flxzt/rnote) by Felix Zwettler and its contributors. It is licensed under GPL-3.0-or-later. See [LICENSE](LICENSE), [AUTHORS](AUTHORS) and [third-party notices](THIRD_PARTY_NOTICES.md).

If you find this fork useful, please consider supporting the original author through [Liberapay](https://liberapay.com/flxzt/donate).
