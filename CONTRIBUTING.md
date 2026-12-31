# Contributing to KorTerm

Thank you for your interest. KorTerm is a personal project, so reviews can take some time.

## Before you start

- Open an issue first for a large change or a new feature, so we can agree on the scope.
- Report security problems privately, as described in [SECURITY.md](SECURITY.md). Do not open a public issue for them.
- By contributing, you agree that your changes use the project license, GPL-3.0-or-later.

## Build and check

```bash
make build   # release binary
make run     # debug build
make check   # format check, clippy with warnings as errors, and all tests
```

Run `make check` before you send a change. It must pass without warnings.
For this project's acceptance workflow, first install the candidate on the test VM
and obtain explicit user approval as required by `AGENTS.md`; run checks afterward.
Every feature and fix also needs its affected user workflow checked in the GUI on
that VM. Before release, complete the [baseline GUI checklist](docs/GUI-RELEASE-CHECKLIST.md)
and record failures, blocked scenarios, and coverage gaps, not just passing tests.

Tests that need a GTK display are marked `#[ignore]`. Run each of them in a separate
process in a separate graphical session or test VM, not your working desktop.
Set `TEST_NAME` to the full test name, including its module path:

```bash
TEST_NAME='chrome::tests::gtk_hover_preview_uses_current_description_and_cancels_on_unmap'
cargo test -p korterm-ui --lib --locked -- --ignored --exact "$TEST_NAME"
```

## Change guidelines

- Keep one topic in one change. Do not mix a fix with unrelated refactoring.
- Follow the style of the surrounding code and run `cargo fmt`.
- Add or update tests for changed behavior.
- Add a line to `CHANGELOG.md` for changes that users can see.
- Follow the [interface requirements](#interface-requirements) when you change the interface.
- Never put passwords, API keys, tokens or real host names in code, tests, logs or screenshots.
  Use placeholders such as `example.com` or `10.0.0.5`.

## Interface requirements

- Match the existing Nord interface, including rounded panels and consistent tooltips.
- Use at least 4.5:1 contrast for ordinary text and 3:1 for large text and icons.
- Give buttons a clickable area of at least 26 by 28 pixels.
- Give icon-only buttons a tooltip and an accessible name.
- Check that controls remain reachable by resizing or scrolling on small screens.

## Send a change

1. Fork the repository and create a branch from `main`.
2. Make your change and run `make check`.
3. Write a short commit message that says what changed and why.
4. Open a pull request and describe how you checked the change.
