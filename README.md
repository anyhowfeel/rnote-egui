<div align="center">
<img src="./crates/rnote-egui/data/icons/scalable/apps/rnote.svg" width="128" alt="Rnote egui fork logo">

# Rnote (egui fork)

Sketch, take handwritten notes, draw diagrams and collaborate in real time.
</div>

> **This is an unofficial fork of [Rnote](https://github.com/flxzt/rnote) by flxzt, not the original project.**
> It is not affiliated with or endorsed by the Rnote authors. For the official app, go to [rnote.flxzt.net](https://rnote.flxzt.net).

## About this fork

- **Built with AI, under supervision.** The changes were written with an AI assistant that I directed and reviewed. They are tested, but they have not had the scrutiny of a long-running community project.
- **No pull requests upstream.** I deliberately did not send these changes to Rnote. They are large, AI-assisted and shaped by my own needs, and I did not want to burden or pollute the upstream project with them.
- **Made for me, shared for anyone.** The features are tailored to how I work. I publish a ready-to-use build in case it is useful to others, with no promise of support or of a roadmap.

## What differs from Rnote

- **egui interface** (eframe + wgpu) instead of GTK4/libadwaita. No system C libraries, a plain `cargo build` is enough.
- **Diagram tool**: shapes, connectors, in-place text, arrow labels, database cardinality heads.
- **Live collaboration**: encrypted peer-to-peer sessions, expiring single-use invites, host approval with a 6-digit check code, live cursors, selections and laser trails, and a follow mode.
- **Windows x64 installer** and an Arch Linux package.

Everything else is Rnote: vector-based drawing, pressure-sensitive stylus input, selection tool, infinite canvas, Pdf, bitmap and Svg import, export to Svg, Pdf, Xopp, Png and Jpeg, and the native `.rnote` file format.

## Support the original author

This fork exists thanks to flxzt's work. If you find it useful, please support the original developer, not me. The Donate entry in the app menu goes to him as well.

<a href="https://liberapay.com/flxzt/donate"><img alt="Donate to flxzt using Liberapay" src="misc/assets/liberapay-donate-button.svg" width="60" height="20"></a>

## Download

Get the latest build from the [Releases](https://github.com/anyhowfeel/rnote-egui/releases) page:

- **Windows**: `rnote-<version>-x64.msi`
- **Arch Linux**: `rnote-<version>-*.pkg.tar.zst`, installed with `sudo pacman -U <file>`

The Windows installer is not code-signed, so SmartScreen may warn you.

## Building

```sh
cargo build --release -p rnote-egui --bin rnote
```

See [BUILDING.md](BUILDING.md) for details.

## License

GPL-3.0-or-later, like Rnote. See [LICENSE](LICENSE). Rnote is copyright of its authors, see [AUTHORS](AUTHORS).

## Credits

- [Rnote](https://github.com/flxzt/rnote) by flxzt and its contributors and translators, which this fork is entirely built on.
- App icon: `notebook-pen` from [Lucide](https://lucide.dev), ISC license.
