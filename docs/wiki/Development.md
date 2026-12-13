# Development

## Make targets

```bash
make build      # release binary
make run        # debug build
make check      # format check, clippy with warnings as errors, and all tests
make packages   # .deb, .rpm and Arch packages in dist/ (needs Docker)
make release    # full release: check, packages, sign, publish code and packages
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

## Release and sync points

When updating versions, URLs, signing keys, or repository instructions, keep these places in sync:

### Version bump

Run `make release VER=vX.Y.Z` from a clean release branch. After preflight, it updates
`Cargo.toml`, the workspace entries in `Cargo.lock`, `CHANGELOG.md`, the AppStream metadata,
and the man page, then creates a local `Release vX.Y.Z` commit. The `Unreleased` notes become
that version's changelog section. If a later release step fails, the commit remains; rerun
with the same `VER` to continue without creating another version commit. Without `VER`, the
workflow uses the version already in `Cargo.toml`.

### Repository URLs and remotes

- `Makefile` (`PKGS_REPO`, `ORIGIN_REMOTE`, `PUBLIC_REMOTE`, `RELEASE_BRANCH`) and `scripts/release.sh` (`FORGEJO_HOST`, `PKGS_REPO`)
- `Cargo.toml` (`repository`, `homepage`)
- `crates/korterm-ui/src/lib.rs` (About dialog website link)
- `data/me.r4ven.KorTerm.metainfo.xml` (`homepage`, `bugtracker`, `vcs-browser`) and `data/korterm.1`
- `scripts/build-packages.sh` (`Homepage`, `URL`, Arch `url`)
- `README.md`, `install.sh`, `docs/wiki/Home.md`, `docs/wiki/Installation.md`, `docs/wiki/Development.md`

### Package repositories, GPG key and install snippets

- `install.sh` (`REPO_BASE`, `KEY_URL`, `EXPECTED_KEY_FPR`, `MIN_GLIBC_*`, `install_deb`, `install_rpm`, `install_arch`)
- `README.md` (`Package repositories` and `Prebuilt packages`)
- `docs/wiki/Installation.md`
- `pkgs` repository (`../../pkgs`): `build/gen_index.py` (renders [pkgs.r4ven.me](https://pkgs.r4ven.me)), `README.md`, `keys/r4ven-pkgs.asc`

### Wiki sync

Edit pages under `docs/wiki/` using full URLs for files outside `docs/wiki/` (repo-relative paths like `../../file` break in standalone wikis), then sync `docs/wiki/*.md` to both wiki repositories:

- Forgejo Wiki: `ssh://git@git.r4ven.me/apps/korterm.wiki.git` (branch `main`)
- GitHub Wiki: `https://github.com/r4ven-me/korterm.wiki.git` (branch `master`)

## Other project documents

The `docs/` directory has design notes: plugins, AI plugin, UI style, GUI testing, session persistence and audits.
