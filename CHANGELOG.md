# Changelog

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

