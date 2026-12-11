# Development

## Make targets

```bash
make build      # release binary
make run        # debug build
make check      # format check, clippy with warnings as errors, and all tests
make packages   # .deb, .rpm and Arch packages in dist/ (needs Docker)
```

Before you send a change, run `make check`. It must pass with no warnings.
See [CONTRIBUTING.md](https://git.r4ven.me/apps/korterm/src/branch/main/CONTRIBUTING.md) for the full guide.

## Crates

| Crate | Role |
|---|---|
| `korterm-core` | PTY session on `alacritty_terminal` |
| `korterm-render` | Glyph atlas, scene and OpenGL backend |
| `korterm-ssh` | Reads and patches `~/.ssh/config`, groups and colours in `hosts.yaml`, ssh command line |
| `korterm-ui` | GTK 4 window, input, settings, themes, mouse and X11 desktop support |
| `korterm-quick` | Quick commands |
| `korterm-record` | Recording storage, archives and index |
| `korterm-ai` | Chat providers, profiles, privacy and history |

`src/main.rs` only connects them.

## GTK tests

Tests that need a GTK display are marked `#[ignore]`. Run each one in its own process,
in a separate graphical session or test VM, not on your working desktop.

```bash
TEST_NAME='chrome::tests::gtk_hover_preview_uses_current_description_and_cancels_on_unmap'
cargo test -p korterm-ui --lib --locked -- --ignored --exact "$TEST_NAME"
```

## Other project documents

The `docs/` directory has design notes: plugins, AI plugin, UI style, GUI testing, session persistence and audits.
