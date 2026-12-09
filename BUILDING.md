# Building

Requires a recent stable Rust toolchain. No system libraries are needed on Windows.

```sh
cargo build --release -p rnote-egui --bin rnote
cargo test --workspace
```

On Linux, install the development packages for xkbcommon, wayland, X11, fontconfig, alsa and Vulkan
(see `.github/workflows/ci.yml` for the exact Debian/Ubuntu package list).

## Packages

- **Windows MSI**: [WiX 4](https://wixtoolset.org) with `packaging/windows/rnote.wxs`.
- **Arch Linux**: `makepkg` in `packaging/arch`.

Both are built by `.github/workflows/release.yml`.
