# KorTerm

**A terminal emulator for Linux with GPU rendering, profiles and themes.**
Built on `alacritty_terminal` and GTK 4 with OpenGL. It fits Cinnamon and stays fast on large output.

<!-- Скриншоты: добавить позже -->

## Highlights

- GPU rendering with a glyph atlas.
- Profiles with their own command, directory, font and theme.
- Built-in themes: Kornord, Solarized, Dracula, Gruvbox. Your own themes are YAML files.
- Tabs, split panes, search in scrollback, rounded window.
- Optional plugins, off by default: SSH hosts, quick commands, session recording, AI assistant.

## Install

Debian, Ubuntu, Linux Mint, Fedora and Arch packages are on [pkgs.r4ven.me](https://pkgs.r4ven.me).
Release files are on the [Releases](https://git.r4ven.me/ivan/korterm/releases) page.

From source:

```bash
make install
korterm
```

## Documentation

Full documentation is in the [wiki](docs/wiki/Home.md):
installation, features, configuration, themes, plugins, AI assistant and development.

## Author

[Ivan Cherniy](https://r4ven.me). Source: [git.r4ven.me/ivan/korterm](https://git.r4ven.me/ivan/korterm).

## License

GNU General Public License v3.0 or later (GPL-3.0-or-later), see [LICENSE](LICENSE).
