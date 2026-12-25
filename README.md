<div align="center">
  <img src="data/Korterm.png" alt="KorTerm" width="160">
  <h1>KorTerm</h1>
  <p><strong>A GPU-accelerated Linux terminal emulator in Rust with tabs, tab groups, split panes, profiles, and optional built-in plugins.</strong></p>
  <p>
    <a href="https://korterm.r4ven.me" target="_blank" rel="noopener noreferrer">Website</a> ·
    <a href="#install">Install</a> ·
    <a href="#in-action">In action</a> ·
    <a href="https://github.com/r4ven-me/korterm/wiki" target="_blank" rel="noopener noreferrer">Wiki</a> ·
    <a href="https://github.com/r4ven-me/korterm/releases" target="_blank" rel="noopener noreferrer">Releases</a> ·
    <a href="https://github.com/r4ven-me/korterm/blob/main/CHANGELOG.md" target="_blank" rel="noopener noreferrer">Changelog</a>
  </p>
  <p>Linux (X11 &amp; Wayland) · Rust + GTK 4 + OpenGL 3.3 + <code>alacritty_terminal</code> · GPL-3.0-or-later · EN / RU interface</p>
</div>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="docs/wiki/media/workspace-kornord-light.jpeg">
    <img src="docs/wiki/media/workspace-kornord-dark.jpeg" alt="KorTerm workspace in Kornord theme with optional SSH, quick commands, and AI assistant panels" width="100%">
  </picture>
  <br>
  <em>Full workspace with optional SSH hosts, tab groups, splits, quick commands, and AI assistant enabled. All plugins are off by default.</em>
</p>

## Why KorTerm

KorTerm combines the GPU rendering speed and VT/PTY engine of `alacritty_terminal` with a native GTK 4 desktop experience: tabs, tab groups, split panes, and profiles work out of the box. Everyday ops tools (SSH hosts, quick commands, session recording, and an AI assistant) are built in as opt-in plugins and stay completely disabled until you turn on the ones you use.

### Out of the box

- **GPU rendering & native UI:** OpenGL 3.3 glyph atlas (single draw call per frame), `alacritty_terminal` VT/PTY emulation, native GTK 4 window on X11 and Wayland, optional native window frame, and EN/RU interface.
- **Tabs, groups, and splits:** split panes side by side or stacked, drag dividers, group related tabs without tmux, restore tab layout between launches, search scrollback with literal text or regex (`Ctrl+Shift+F`), and toggle the window globally with `korterm --toggle`.
- **Profiles and themes:** give each workflow its own YAML profile (`korterm --profile Work`), pick from 4 dark/light built-in theme pairs (Kornord, Solarized, Dracula, Gruvbox), or load custom YAML themes.
- **Desktop & safety polish:** optional multi-line Advanced Paste editor (`paste-confirm`), `http`/`https`-only links, and a StatusNotifier tray icon with a per-profile colored badge.

### Optional plugins (all off by default)

- **[SSH hosts](docs/wiki/Plugin-SSH-Hosts.md):** side panel (`F3`) reading and editing `~/.ssh/config` directly, with colored groups, instant search, SFTP launch, and Secret Service keyring password storage.
- **[Quick commands](docs/wiki/Plugin-Quick-Commands.md):** bottom command bar and searchable all-commands popup (`F2`), command groups, and safe full-script paste.
- **[Session recording](docs/wiki/Plugin-Session-Recording.md):** record a tab, a session, or every window into asciinema-compatible archives with keyring-backed encryption and read-only in-tab playback.
- **[AI assistant](docs/wiki/Plugin-AI-Assistant.md):** one shared conversation per window across tabs and panes, OpenAI-compatible APIs (plus an offline Mock profile), explicit selection/capture attachments with heuristic secret masking, and an explicit confirmation overlay before running commands. Terminal history is never sent automatically. See [AI privacy and upgrade](docs/wiki/Plugin-AI-Privacy-and-Upgrade.md).

## In action

![Tabs, groups, and splits demo](docs/wiki/media/panes_tabs_groups.gif)

<details>
  <summary>Minimal default mode (no plugins)</summary>
  <p>
    <img src="docs/wiki/media/minimal-kornord-dark.jpeg" alt="Minimal KorTerm window in Kornord Dark" width="49%">
    <img src="docs/wiki/media/minimal-kornord-light.jpeg" alt="Minimal KorTerm window in Kornord Light" width="49%">
  </p>
</details>

<details>
  <summary>SSH manager (GIF)</summary>
  <img src="docs/wiki/media/plugin_ssh_manager.gif" alt="SSH manager side panel demo">
</details>

<details>
  <summary>Quick commands (GIF)</summary>
  <img src="docs/wiki/media/plugin_quick_commands.gif" alt="Quick commands bar and F2 search demo">
</details>

<details>
  <summary>AI assistant (GIF)</summary>
  <img src="docs/wiki/media/plugin_ai_assistant.gif" alt="AI assistant plugin demo">
</details>

<details>
  <summary>Session recording (GIF)</summary>
  <img src="docs/wiki/media/session_recording.gif" alt="Session recording and playback demo">
</details>

<details>
  <summary>Scrollback search &amp; sessions (GIF)</summary>
  <img src="docs/wiki/media/search.gif" alt="Scrollback search demo">
  <img src="docs/wiki/media/sessions_windows.gif" alt="Sessions and windows demo">
</details>

Try the interactive 16-theme switcher (Dark/Light, Full/Minimal) on [korterm.r4ven.me](https://korterm.r4ven.me), or browse all palettes on the [Themes](docs/wiki/Themes.md) wiki page.

## Install

Signed APT, RPM, and Arch packages are published on [pkgs.r4ven.me](https://pkgs.r4ven.me) for **Debian 13+, Ubuntu 24.04+, Linux Mint 22+, Fedora, and Arch Linux** (`x86_64`, `glibc 2.39+`; Hack Nerd Font Mono is included). On other architectures or older glibc systems, build from source.

```bash
curl --proto '=https' --tlsv1.2 -fsSL https://git.r4ven.me/apps/korterm/raw/branch/main/install.sh -o install.sh
less install.sh   # inspect before running
bash install.sh
```

`install.sh` checks OS, architecture, `glibc`, and the repository GPG key fingerprint before making changes, and supports `--dry-run`, `--repo-only`, and `--yes`.

See the [Installation guide](docs/wiki/Installation.md) for manual APT/DNF/pacman setup, signed standalone packages from [GitHub Releases](https://github.com/r4ven-me/korterm/releases), and building from source (`make install`).

## Documentation

- [Wiki home](docs/wiki/Home.md): start here if you're new to KorTerm.
- [Installation](docs/wiki/Installation.md): repositories, release verification, and building from source.
- [Features](docs/wiki/Features.md): shortcuts, tabs, splits, search, tray icon, and `--toggle`.
- [Configuration](docs/wiki/Configuration.md): global profiles, CLI options, and `config.yaml` keys.
- [Themes](docs/wiki/Themes.md): built-in dark/light pairs, custom YAML themes, and palette editing.
- [Plugins](docs/wiki/Plugins.md): overview of SSH hosts, quick commands, session recording, and AI assistant.
- [Development](docs/wiki/Development.md) & [Contributing](CONTRIBUTING.md): build commands, crates, and GTK tests.
- [Security policy](SECURITY.md): trust boundaries and private vulnerability reporting.
- Full walkthrough in the blog: [English](https://r4ven.me/en/software/korterm-gpu-terminal-na-rust-dlya-linux-s-bystrymi-komandami-ssh-menedzherom-i-ai-integratsiey/) · [Russian](https://r4ven.me/software/korterm-gpu-terminal-na-rust-dlya-linux-s-bystrymi-komandami-ssh-menedzherom-i-ai-integratsiey/).

## Community, updates & feedback

- **Website:** [korterm.r4ven.me](https://korterm.r4ven.me)
- **Updates & news (Telegram channel):** [@r4ven_me_korterm](https://t.me/r4ven_me_korterm)
- **Questions & discussion (Telegram chat):** [@r4ven_me_chat](https://t.me/r4ven_me_chat)
- **Bug reports & PRs:** [GitHub Issues](https://github.com/r4ven-me/korterm/issues) · [Source on Forgejo](https://git.r4ven.me/apps/korterm)
- **Direct contact / security reports:** [kar-kar@r4ven.me](mailto:kar-kar@r4ven.me) (please report security issues privately per [SECURITY.md](SECURITY.md))

By [Ivan Cherniy](https://r4ven.me). Licensed under the [GNU General Public License v3.0 or later](LICENSE) (GPL-3.0-or-later).
