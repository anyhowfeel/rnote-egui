# Changelog

## 0.16.1 - 2026-12-29

### Fixes

- Linux: pens work on Wayland, with pressure, tilt, the eraser end and both side buttons. The first button pans while hovering, as on Windows. Menus and buttons react to the pen too.
- Linux: a pen reported by several tablet devices, as with OpenTabletDriver, no longer draws every stroke twice.
- The InkTeX v4 formula model downloads again. The file was replaced upstream and no longer matched its checksum.

### Text recognition

- Recognition is built in, as for formulas. Download the model once in Settings, then handwriting turns into text offline. A separate recognizer program can still be used.
- The window that teaches Rnote your handwriting writes with the same pen as the page, and scribble to erase works in it.

## 0.16.0 - 2026-12-27

### Artist mode

- Switch between notes and art with the palette button or `Ctrl+Shift+B`. Each mode has its own brushes, and favorites can be pinned to the toolbar.
- New brushes: fineliner, fountain pen, brush pen, calligraphy, pencils, charcoal, chalk, crayon, pastel, felt, dry brush, dry ink, gouache, airbrush, spray, grain and halftone.
- Watercolor is simulated: wet colors mix, pigment gathers at the edges and layers darken once dry. Add water, lift paint with the sponge, pause drying or show where the paper is wet. Choose how long it takes to dry.
- Fill closed areas on a layer with any brush.
- Pick a color from the canvas with the eyedropper or `Ctrl+Shift+C`.
- Draw on layers that can be hidden, locked, reordered, duplicated and merged.
- Cold press, hot press and recycled paper, also in exports.

### Brushes

- Painting over a textured stroke now fills the bare spots. **Fill Gaps** and **Press Harder to Fill** cover them in one pass.
- Quick sizes, the size circle at the cursor and scribble to erase are remembered for each brush, or shared by all of them.
- Scribble to erase recognizes more zigzags and works with every brush except the highlighter, water and sponge by default.

### Notes

- Formula recognition is built in and uses [InkTeX v4 by Wosca](https://github.com/Wosca/inktex/releases/tag/v0.7.0-inktex-v4). Download the model once in Settings, then it runs offline. The model is for non-commercial use only.
- Snapped circles tolerate rougher drawing and curves are smoother.
- Document presets, including one for PDFs.

### Performance

- Long strokes, large documents and PDFs draw and scroll faster.

### Fixes

- Diagram shapes and arrows that lie close together can be selected again.
- Dashes look the same with light and firm pressure.
- Brackets around LaTeX matrices grow with the matrix.

## 0.15.2 - 2026-12-17

### Live collaboration

- LAN announcements are now off by default. Enable them under **Device identity and privacy** when you want nearby devices to find your session.
- Use temporary keys or save a device identity in the system credential store. Compare public keys by QR code and optionally require a specific host key before joining.
- Remove approved devices even when offline. **Reset access and start fresh** disconnects guests and creates a new temporary host key and invite.
- Generated invitations now contain 130 random bits. Revoking an invite also cancels pending requests.

### Self-hosted workspaces

- The native Rust server replaces the Node.js service. A Linux AMD64 Docker image is included.
- The desktop encrypts document contents before upload. File names, sizes and revisions remain visible to the server. You can restrict HTTPS trust to a dedicated certificate authority.

**Upgrading from 0.15.1** — Back up your SQLite database first. Existing workspaces require explicit legacy mode, which stores plaintext. Follow the [migration guide](https://github.com/anyhowfeel/rnote-egui/blob/v0.15.2/server/README.md#legacy-workspaces) to move documents to an encrypted workspace.

See the [security review and limitations](https://github.com/anyhowfeel/rnote-egui/blob/v0.15.2/server/SECURITY.md) for identity verification and recovery instructions.

## 0.15.1 - 2026-12-16

- Annotate PDFs on fixed pages, insert blank pages, duplicate pages and delete pages.
- Draw dashed and dotted strokes, use a textured pencil and choose whether overlapping highlights darken.
- Insert and edit LaTeX formulas with a live preview.
- Browse and publish documents in a self-hosted [shared workspace](server/README.md).
- Download optional handwriting models in Settings. Converting handwriting to text or LaTeX still requires a compatible external recognizer.

## 0.15.0 - 2026-12-09

### Added
- Diagram tool: shapes, connectors, in-place text, arrow labels, database cardinality heads.
- Live collaboration: encrypted P2P sessions, expiring single-use invites, host approval with a 6-digit check code, ban by key.
- Live cursors, selections and laser trails for every collaborator.
- Windows x64 `.msi` installer and Arch Linux package.

### Changed
- Rewritten UI on egui.
- Collaboration syncs typed operations (move, add points, insert, delete, field edits) instead of polling the whole document: strokes appear while being drawn and moves never re-render.

### Security
- Hardened file import (size caps, SVG local-file reads blocked, workspace path traversal) and remote data validation.
- Every peer operation is validated and rate-limited before it touches the document.
- Executables opened from the workspace browser ask for confirmation.

