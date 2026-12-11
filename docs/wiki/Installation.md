# Installation

## Quick install script

[install.sh](https://git.r4ven.me/apps/korterm/src/branch/main/install.sh) verifies OS, architecture (`x86_64`), glibc (>= 2.39) and the repository GPG key fingerprint (`481330D29FA72793AB96593077E42C668BED0B72`), configures the [pkgs.r4ven.me](https://pkgs.r4ven.me) repository and installs `korterm` (`--dry-run`, `--repo-only`, `--yes`):

```bash
curl --proto '=https' --tlsv1.2 -fsSL https://git.r4ven.me/apps/korterm/raw/branch/main/install.sh -o install.sh
less install.sh
bash install.sh
```

## Package repositories (pkgs.r4ven.me)

### Debian, Ubuntu, Linux Mint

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

### Fedora / RHEL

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

### Arch Linux

```bash
curl --proto '=https' --tlsv1.2 -fsSL https://pkgs.r4ven.me/r4ven-pkgs.asc | sudo pacman-key --add -
sudo pacman-key --lsign-key 481330D29FA72793AB96593077E42C668BED0B72
printf '\n[r4ven]\nSigLevel = Required DatabaseRequired\nServer = https://pkgs.r4ven.me/arch/$arch\n' | sudo tee -a /etc/pacman.conf
sudo pacman -Syu --needed korterm
```

The repositories are signed. The usual update command brings new versions.
Details: [ivan/pkgs](https://git.r4ven.me/ivan/pkgs).

## Release files (.deb, .rpm, Arch)

Download the package, `.asc` signature, `SHA256SUMS`, `SHA256SUMS.asc` and `r4ven-pkgs.asc` from [GitHub Releases](https://github.com/r4ven-me/korterm/releases) (checksums and repository links are also on [Forgejo Releases](https://git.r4ven.me/apps/korterm/releases)), then:

```bash
gpg --show-keys --with-fingerprint r4ven-pkgs.asc   # verify: 4813 30D2 9FA7 2793 AB96  5930 77E4 2C66 8BED 0B72
gpg --no-default-keyring --keyring ./korterm-release.kbx --import r4ven-pkgs.asc
gpg --no-default-keyring --keyring ./korterm-release.kbx --verify SHA256SUMS.asc SHA256SUMS
sha256sum -c SHA256SUMS --ignore-missing
sudo apt install ./korterm_<version>_amd64.deb              # Debian, Ubuntu, Linux Mint
sudo dnf install ./korterm-<version>-1.x86_64.rpm           # Fedora
sudo pacman -U ./korterm-<version>-1-x86_64.pkg.tar.zst     # Arch Linux
```

Packages are built for `x86_64` / `amd64` on Ubuntu 24.04 (glibc 2.39). They run on Ubuntu 24.04+, Debian 13+, Linux Mint 22+, Fedora/RHEL and Arch Linux. The package installs the default font, Hack Nerd Font Mono, and the licence notices in `/usr/share/doc/korterm/`.

## From source

```bash
git clone https://git.r4ven.me/apps/korterm.git
cd korterm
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
[pkgs](https://git.r4ven.me/ivan/pkgs) project: push the tag to `origin`, then run
`make release SRC=../korterm/dist REPO=apps/korterm TAG=vX.Y.Z` there (or use `make release` in KorTerm).
