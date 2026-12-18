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
- One current AI conversation per window, shared across its tabs, panes and sessions. Switching terminals never starts a new chat. The user explicitly creates or selects conversations; terminal actions target the active pane by default or an explicitly selected session, with in-flight actions pinned to their original target.

## Install

Signed `deb`, `rpm` and Arch packages (`x86_64`, glibc 2.39+: Debian 13+, Ubuntu 24.04+, Linux Mint 22+, Fedora, Arch Linux) are published at [pkgs.r4ven.me](https://pkgs.r4ven.me) (signing key fingerprint: `481330D29FA72793AB96593077E42C668BED0B72`).

### Quick install script

[install.sh](install.sh) checks OS, architecture, glibc version and the GPG key fingerprint, configures the `pkgs.r4ven.me` repository and installs `korterm` (supports `--dry-run`, `--repo-only`, `--yes`):

```bash
curl --proto '=https' --tlsv1.2 -fsSL https://git.r4ven.me/apps/korterm/raw/branch/main/install.sh -o install.sh
less install.sh   # inspect before running
bash install.sh
```

### Package repositories ([pkgs.r4ven.me](https://pkgs.r4ven.me))

#### Debian, Ubuntu, Linux Mint

```bash
curl --proto '=https' --tlsv1.2 -fsSL https://pkgs.r4ven.me/r4ven-pkgs.asc -o r4ven-pkgs.asc
gpg --show-keys --with-fingerprint r4ven-pkgs.asc   # verify: 4813 30D2 9FA7 2793 AB96  5930 77E4 2C66 8BED 0B72
sudo install -d -m 0755 /etc/apt/keyrings
sudo install -m 0644 r4ven-pkgs.asc /etc/apt/keyrings/r4ven-pkgs.asc
sudo tee /etc/apt/sources.list.d/r4ven.sources << 'EOF'
Types: deb
URIs: https://pkgs.r4ven.me/deb
Suites: stable
Components: main
Architectures: amd64
Signed-By: /etc/apt/keyrings/r4ven-pkgs.asc
EOF
sudo apt update && sudo apt install korterm
```

#### Fedora / RHEL

```bash
sudo tee /etc/yum.repos.d/r4ven.repo << 'EOF'
[r4ven]
name=r4ven.me packages
baseurl=https://pkgs.r4ven.me/rpm/$basearch
enabled=1
gpgcheck=1
repo_gpgcheck=1
gpgkey=https://pkgs.r4ven.me/r4ven-pkgs.asc
EOF
sudo dnf install korterm   # confirm fingerprint 481330D29FA72793AB96593077E42C668BED0B72 on prompt
```

#### Arch Linux

```bash
curl --proto '=https' --tlsv1.2 -fsSL https://pkgs.r4ven.me/r4ven-pkgs.asc | sudo pacman-key --add -
sudo pacman-key --lsign-key 481330D29FA72793AB96593077E42C668BED0B72
printf '\n[r4ven]\nSigLevel = Required DatabaseRequired\nServer = https://pkgs.r4ven.me/arch/$arch\n' | sudo tee -a /etc/pacman.conf
sudo pacman -Syu --needed korterm
```

### Prebuilt packages (GitHub Releases)

Standalone `.deb`, `.rpm`, Arch `.pkg.tar.zst` packages, detached `.asc` signatures, `SHA256SUMS`, `SHA256SUMS.asc` and `r4ven-pkgs.asc` are published on [GitHub Releases](https://github.com/r4ven-me/korterm/releases) (checksums and repository links are also on [Forgejo Releases](https://git.r4ven.me/apps/korterm/releases)):

```bash
gpg --show-keys --with-fingerprint r4ven-pkgs.asc   # verify: 4813 30D2 9FA7 2793 AB96  5930 77E4 2C66 8BED 0B72
gpg --no-default-keyring --keyring ./korterm-release.kbx --import r4ven-pkgs.asc
gpg --no-default-keyring --keyring ./korterm-release.kbx --verify SHA256SUMS.asc SHA256SUMS
sha256sum -c SHA256SUMS --ignore-missing

sudo apt install ./korterm_<version>_amd64.deb           # Debian, Ubuntu, Linux Mint
sudo dnf install ./korterm-<version>-1.x86_64.rpm        # Fedora
sudo pacman -U ./korterm-<version>-1-x86_64.pkg.tar.zst  # Arch Linux
```

### Build from source

Requires stable Rust, a C toolchain, `pkg-config` and development libraries for GTK 4.10+, fontconfig, FreeType and OpenGL (on Debian/Ubuntu/Linux Mint: `build-essential pkg-config libgtk-4-dev libfontconfig-dev libfreetype-dev libgl-dev`):

```bash
git clone https://git.r4ven.me/apps/korterm.git
cd korterm
make install   # installs binary to ~/.local/bin; desktop entry, icons and fonts to ~/.local/share
korterm
```

Ensure `~/.local/bin` is in `PATH`. Run `make uninstall` to remove files installed by `make install`. See [Installation](docs/wiki/Installation.md#from-source) for full requirements.

## Documentation

Full documentation is in the [wiki](docs/wiki/Home.md):
installation, features, configuration, themes, plugins, AI assistant and development.

## Author

[Ivan Cherniy](https://r4ven.me). Source: [git.r4ven.me/apps/korterm](https://git.r4ven.me/apps/korterm) · Mirror: [github.com/r4ven-me/korterm](https://github.com/r4ven-me/korterm).

## License

GNU General Public License v3.0 or later (GPL-3.0-or-later), see [LICENSE](LICENSE).
