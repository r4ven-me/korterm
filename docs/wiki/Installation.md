# Installation

## Package repositories (pkgs.r4ven.me)

### Debian, Ubuntu, Linux Mint

```bash
sudo install -d -m 0755 /etc/apt/keyrings
sudo curl -fsSL https://pkgs.r4ven.me/r4ven-pkgs.asc -o /etc/apt/keyrings/r4ven-pkgs.asc
sudo tee /etc/apt/sources.list.d/r4ven.sources << EOF
Types: deb
URIs: https://pkgs.r4ven.me/deb
Suites: stable
Components: main
Signed-By: /etc/apt/keyrings/r4ven-pkgs.asc
EOF
sudo apt update && sudo apt install korterm
```

### Fedora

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
sudo dnf install korterm
```

### Arch Linux

The key fingerprint is on [pkgs.r4ven.me](https://pkgs.r4ven.me).

```bash
curl -fsSL https://pkgs.r4ven.me/r4ven-pkgs.asc | sudo pacman-key --add -
sudo pacman-key --lsign-key <FINGERPRINT>
sudo tee -a /etc/pacman.conf << 'EOF'
[r4ven]
Server = https://pkgs.r4ven.me/arch/$arch
EOF
sudo pacman -Sy korterm
```

The repositories are signed. The usual update command brings new versions.
Details: [ivan/pkgs](https://git.r4ven.me/ivan/pkgs).

## Release files (.deb, .rpm, Arch)

Download the package and `SHA256SUMS` from the
[Releases](https://git.r4ven.me/apps/korterm/releases) page, then:

```bash
sha256sum -c SHA256SUMS --ignore-missing
sudo apt install ./korterm_<version>_amd64.deb              # Debian, Ubuntu, Linux Mint
sudo dnf install ./korterm-<version>-1.x86_64.rpm           # Fedora
sudo pacman -U ./korterm-<version>-1-x86_64.pkg.tar.zst     # Arch Linux
```

Packages are built for amd64 on Ubuntu 24.04 (glibc 2.39). They run on Ubuntu 24.04 or newer,
Debian 13 and Linux Mint 22. The package installs the default font, Hack Nerd Font Mono, and
the licence notices in `/usr/share/doc/korterm/`.

## From source

```bash
make install            # binary to ~/.local/bin; desktop entry, icons and fonts to ~/.local/share
korterm
```

### Requirements

- Stable Rust, a C toolchain, `pkg-config`.
- Development files for GTK 4.10+, fontconfig, FreeType and OpenGL.
- OpenGL 3.3 support at run time.
- On Linux Mint 22: `build-essential`, `pkg-config`, `libgtk-4-dev`, `libfontconfig-dev`,
  `libfreetype-dev` and `libgl-dev`.
- Tests also need `python3` for recording-format checks.
- The SSH plugin needs `ssh`. Saved passwords normally need a Secret Service keyring.
- Opening SFTP needs a file manager with SFTP support.

### PATH

Make sure `~/.local/bin` is in `PATH` before you run `korterm`:

```bash
export PATH="$HOME/.local/bin:$PATH"
command -v korterm
```

Add the export to your shell configuration if needed.

### Removal

Run `make uninstall` to remove the files that `make install` placed.
Use the same `PREFIX` for installation and removal if you override its default.
Removal keeps your configuration and recordings.

## Building packages with Docker

Run `scripts/build-packages.sh` from a clean checkout. The script writes `.deb`, `.rpm` and Arch
packages to `dist/`. Packages are signed and published by the
[pkgs](https://git.r4ven.me/ivan/pkgs) project: push the tag to `public`, then run
`make release SRC=../korterm/dist REPO=apps/korterm TAG=vX.Y.Z` there.
