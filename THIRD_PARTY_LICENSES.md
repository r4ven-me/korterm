# Third-party licenses

## Tabler Icons

KorTerm embeds the outline icon set from [Tabler Icons](https://github.com/tabler/tabler-icons), version 3.50.0.

Copyright © 2020–2026 Paweł Kuna

Tabler Icons is licensed under the MIT License. The complete license text is distributed with the embedded resources at:

`crates/korterm-ui/resources/tabler/LICENSE`

The pinned source and version are recorded in:

`crates/korterm-ui/resources/tabler/VERSION`

## Hack Nerd Font Mono

The `.deb` package installs four styles of [Hack Nerd Font Mono](https://github.com/ryanoasis/nerd-fonts), Nerd Fonts version 3.5.1, as the default terminal font. The files are in `packaging/fonts/`.

- Hack: Copyright 2018 Source Foundry Authors, MIT License.
- DejaVu: public domain.
- Bitstream Vera Sans Mono: Copyright 2003 Bitstream Inc., Bitstream Vera License with the Reserved Font Names "Bitstream" and "Vera".
- Nerd Fonts patches: MIT License.

The complete texts are in `packaging/fonts/LICENSE.md`, and the package installs them as `/usr/share/doc/korterm/Hack-Nerd-Font-LICENSE.md`.

## Rust dependencies

The notices of every Rust crate in the Linux binary are generated at build time by [cargo-about](https://github.com/EmbarkStudios/cargo-about) from `packaging/about.toml` and `packaging/about.hbs`. The package installs the result as `/usr/share/doc/korterm/THIRD_PARTY_NOTICES.txt`. To generate it yourself:

```bash
cargo install cargo-about --locked --features cli
cargo about generate --locked --fail -c packaging/about.toml packaging/about.hbs > THIRD_PARTY_NOTICES.txt
```

## Code built in from C sources

Two Rust crates compile C code into the binary: Zstandard (BSD-3-Clause) through `zstd-sys`, and SQLite (public domain) through `libsqlite3-sys`. Their notices are in `packaging/bundled-c-notices.txt`, installed as `/usr/share/doc/korterm/bundled-c-notices.txt`.
