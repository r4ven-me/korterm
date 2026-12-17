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
with the same `VER` to continue without creating another version commit. Forgejo
publication runs last and supports adding missing assets to an existing release.
Existing drafts retain their draft status and must be published manually after inspection. To retry only package
repository publication, use `make publish-pkgs`. Without `VER`, the
workflow uses the version already in `Cargo.toml`.

### Signed packages on Forgejo Releases

`make publish-origin-pkgs` publishes the version from `Cargo.toml` (or matching `VER`)
to https://git.r4ven.me/apps/korterm/releases. It uses `dist/release-vX.Y.Z`,
prepared by `make sign`, not an arbitrary newest file from `dist/`.

```bash
make packages
make sign
make publish-origin       # push code and tag first, from the clean release branch
make publish-origin-pkgs
```

Provide `FORGEJO_PUBLIC_TOKEN` for `git.r4ven.me` through the environment using your secret manager, with
repository-write access to `apps/korterm`. Do not put the token in the Makefile,
command-line arguments, or committed files. Python 3 is required; no Forgejo CLI
is needed. The token is sent only to the HTTPS API on `FORGEJO_HOST` (default
`git.r4ven.me`); redirects are refused. For `FORGEJO_HOST=forgejo.r4ven.lan`,
only `FORGEJO_TOKEN` is used. There is no fallback between these credentials;
other hosts are rejected until an explicit credential mapping is added.
Both tokens are removed from unrelated release subprocess environments.
`PKGS_REPO` selects the repository.

The command verifies all package signatures, the signed `SHA256SUMS`, and hashes
before uploading DEB, RPM and Arch packages, their `.asc` signatures,
`SHA256SUMS`, `SHA256SUMS.asc`, and `r4ven-pkgs.asc`. A trusted `PUBLIC_KEY` is
required (defaults to `PKGS_DIR/keys/r4ven-pkgs.asc`). Signing uses the existing
KeePassXC/key-file configuration; private keys are never uploaded.

The tag must already exist remotely. New releases start as drafts and are published
only after all assets succeed; prerelease versions are marked as such. For an existing
release, the command uploads only missing files. Existing files with matching names
are downloaded from the same HTTPS host and compared by size and SHA-256 before any
uploads; a mismatch aborts without overwriting or deleting anything. Unrelated assets,
release notes and publication status are preserved. Run only one publisher per release
at a time. Retry after a partial upload with the same signed bundle:
`make publish-origin-pkgs VER=v0.9.8`. An existing draft stays a draft and must be
published manually after inspection. No tag changes or full `make release` are needed. `DRY_RUN=1 make publish-origin-pkgs`
previews the asset list without API requests or a token; an existing bundle is
still verified. The full `make release` workflow now includes this publication.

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
