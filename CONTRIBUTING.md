# Contributing

Bug reports, fixes and testing on other machines are all welcome. This is a small project, so a reply can take a few days.

This repository is a fork. If a problem also happens in the original GTK app, report it to [flxzt/rnote](https://github.com/flxzt/rnote/issues) instead.

## Reporting a bug

1. Try the [latest release](https://github.com/anyhowfeel/rnote-egui/releases/latest).
2. Search the [open and closed issues](https://github.com/anyhowfeel/rnote-egui/issues?q=is%3Aissue).
3. Open a [bug report](https://github.com/anyhowfeel/rnote-egui/issues/new/choose), one bug per issue.

Steps that reproduce the bug help the most. For pen problems, name the tablet, its driver and your desktop. A file that shows the problem is useful too, but remove private notes first.

On Linux you can get more detailed logs from a terminal:

```sh
RUST_LOG=warn,rnote=debug,rnote_canvas=debug rnote
```

Security problems go through [private reporting](SECURITY.md), not a public issue.

## Suggesting a feature

Describe what you are trying to do before the solution you have in mind. For anything bigger than a small fix, open an issue before writing code so we can agree on the approach.

## Sending a pull request

Issues labelled [good first issue](https://github.com/anyhowfeel/rnote-egui/labels/good%20first%20issue) are a good place to start. Comment on the issue if you plan to work on it.

[BUILDING.md](BUILDING.md) lists what you need to build. Work on a branch of your fork, not on its `main`, and run the same checks as CI:

```sh
cargo fmt --check
cargo test --workspace --locked
```

If you changed `server/`:

```sh
cargo fmt --manifest-path server/Cargo.toml --check
cargo clippy --locked --manifest-path server/Cargo.toml --all-targets -- -D warnings
cargo test --locked --manifest-path server/Cargo.toml
```

Then:

- Keep each pull request to one fix or feature, without unrelated formatting or refactoring.
- Add a test when the behaviour can be tested. Try pen, touch and interface changes by hand, and say on which system.
- Add a screenshot or a short recording if the interface changes.
- Add a line to `CHANGELOG.md` if users will notice the change. Put it in an `Unreleased` section at the top, and create that section if it is missing.
- Leave version numbers alone. They change in the release commit.

You are responsible for what you submit, whatever tools you used to write it. Read it, run it, and be ready to explain it in review.

### Commits

Start the subject with a type, as in the existing history:

```
fix: keep the selection when the page is resized
feat: dashed strokes in PDF export
docs: list the Fedora packages
```

Use the body to say why, if the subject is not enough. `main` has a linear history: pull requests are squashed, or rebased when each commit stands on its own. Update your branch with a rebase instead of a merge.

## Finding your way around

| Path | Contents |
| --- | --- |
| `crates/rnote-egui` | The application: windows, panels, settings, recognition |
| `crates/rnote-canvas` | The drawing surface and pen, touch and mouse input |
| `crates/rnote-engine` | Documents, strokes, pens, import and export |
| `crates/rnote-compose` | Shapes, paths and stroke styles |
| `crates/rnote-frame`, `crates/rnote-render` | The display list, SVG and PDF output |
| `crates/rnote-collab` | Peer-to-peer sessions |
| `crates/rnote-cli` | Command line tool |
| `server` | The self-hosted workspace, built separately |
| `packaging` | Windows installer and Arch package |

## Conduct

Be kind and stick to the technical point. Insults and harassment get removed, and repeat offenders get blocked.

## Licence

Contributions are licensed under [GPL-3.0-or-later](LICENSE), like the rest of the project.
