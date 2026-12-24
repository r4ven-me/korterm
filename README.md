# KorTerm

![KorTerm logo](data/Korterm.png)

**A GPU-accelerated terminal emulator for Linux with tabs, split panes, and profiles.**

KorTerm is written in Rust and uses GTK 4, OpenGL, and `alacritty_terminal`.

[Install](#install) · [Wiki](docs/wiki/Home.md) · [Releases](https://github.com/r4ven-me/korterm/releases) · [Changelog](CHANGELOG.md)

## Highlights

- **Workspace:** open tabs, split panes side by side or stacked, and search scrollback with literal text or regular expressions. See [Features](docs/wiki/Features.md).
- **Profiles and themes:** give each profile its own command, working directory, font, and colours. Choose a [built-in theme](docs/wiki/Themes.md) such as Kornord Dark, or load your own YAML theme.
- **Optional plugins:** manage [SSH hosts](docs/wiki/Plugin-SSH-Hosts.md), save [quick commands](docs/wiki/Plugin-Quick-Commands.md), or [record and replay terminal output](docs/wiki/Plugin-Session-Recording.md). Plugins are off by default.
- **AI assistant:** one current conversation per window, shared across tabs and panes. Terminal actions target the active pane by default or a session you explicitly select. In-flight actions stay bound to the original session. See the [assistant guide](docs/wiki/Plugin-AI-Assistant.md) and [privacy notes](docs/wiki/Plugin-AI-Privacy-and-Upgrade.md).

## Install

Signed APT, RPM, and Arch packages are available from [pkgs.r4ven.me](https://pkgs.r4ven.me) for `x86_64` systems with glibc 2.39 or newer.

```bash
curl --proto '=https' --tlsv1.2 -fsSL https://git.r4ven.me/apps/korterm/raw/branch/main/install.sh -o install.sh
less install.sh   # inspect before running
bash install.sh
```

The [installation guide](docs/wiki/Installation.md) covers supported distributions, manual repository setup, release file verification, and building from source.

## Documentation

- [Wiki home](docs/wiki/Home.md) — start here if you're new to KorTerm.
- [Configuration](docs/wiki/Configuration.md) — profiles, settings, and `config.yaml`.
- [Development](docs/wiki/Development.md) and [Contributing](CONTRIBUTING.md) — build instructions and contribution guidelines.
- [Security policy](SECURITY.md) — how to report a security issue privately.

## Project

By [Ivan Cherniy](https://r4ven.me). [Source on Forgejo](https://git.r4ven.me/apps/korterm) · [GitHub mirror](https://github.com/r4ven-me/korterm).

Licensed under the [GNU General Public License v3.0 or later](LICENSE) (GPL-3.0-or-later).
