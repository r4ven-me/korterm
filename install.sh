#!/usr/bin/env bash
# Check system compatibility, configure the signed pkgs.r4ven.me repository,
# and install KorTerm on Debian/Ubuntu/Linux Mint, Fedora/RHEL, or Arch Linux.
set -Eeuo pipefail

REPO_BASE="https://pkgs.r4ven.me"
KEY_URL="${REPO_BASE}/r4ven-pkgs.asc"
EXPECTED_KEY_FPR="481330D29FA72793AB96593077E42C668BED0B72"
MIN_GLIBC_MAJOR=2
MIN_GLIBC_MINOR=39

ASSUME_YES=0
REPO_ONLY=0
DRY_RUN=0

WORK_DIR=""
ETC_TMP=""
SUDO=""

cleanup() {
    trap - SIGINT SIGHUP SIGTERM SIGQUIT ERR EXIT
    [[ "$BASHPID" == "$$" ]] || return 0
    if [[ -n "$ETC_TMP" ]]; then
        if [[ -n "$SUDO" ]]; then
            "$SUDO" rm -f -- "$ETC_TMP" > /dev/null 2>&1 || true
        else
            rm -f -- "$ETC_TMP" > /dev/null 2>&1 || true
        fi
    fi
    if [[ -n "$WORK_DIR" && -d "$WORK_DIR" ]]; then
        if [[ -d "${WORK_DIR}/gnupg" ]]; then
            GNUPGHOME="${WORK_DIR}/gnupg" gpgconf --kill all > /dev/null 2>&1 || true
        fi
        rm -rf -- "$WORK_DIR"
    fi
    return 0
}
# shellcheck disable=SC2154 # rc is assigned inside the trap string itself
trap 'rc=$?; cleanup; exit $rc' SIGINT SIGHUP SIGTERM SIGQUIT ERR EXIT

log_info() {
    printf '[install] %s\n' "$*"
}

log_warn() {
    printf '[install] WARN: %s\n' "$*" >&2
}

log_error() {
    printf '[install] ERROR: %s\n' "$*" >&2
    exit 1
}

usage() {
    cat << EOF
Usage: $(basename "$0") [OPTIONS]

Verify system requirements, add the signed ${REPO_BASE} repository, and install KorTerm.

Options:
  -y, --yes         Proceed without interactive confirmation
      --repo-only   Configure the repository and key without installing korterm
      --dry-run     Run checks and print planned steps without modifying the system
  -h, --help        Show this help message
EOF
}

parse_args() {
    while [[ $# -gt 0 ]]; do
        case "$1" in
            -y | --yes)
                ASSUME_YES=1
                ;;
            --repo-only)
                REPO_ONLY=1
                ;;
            --dry-run)
                DRY_RUN=1
                ;;
            -h | --help)
                usage
                exit 0
                ;;
            *)
                log_error "Unknown option: $1 (use --help for usage)"
                ;;
        esac
        shift
    done
}

require_cmd() {
    local cmd="$1"
    command -v "$cmd" > /dev/null 2>&1 || log_error "Required command '${cmd}' is not installed"
}

run_root() {
    if [[ "$DRY_RUN" == "1" ]]; then
        printf '[dry-run]'
        if [[ -n "$SUDO" ]]; then
            printf ' %q' "$SUDO"
        fi
        printf ' %q' "$@"
        printf '\n'
        return 0
    fi
    if [[ -n "$SUDO" ]]; then
        "$SUDO" "$@"
    else
        "$@"
    fi
}

parse_os_release_field() {
    local field="$1"
    awk -v key="$field" '
        index($0, key "=") == 1 {
            val = substr($0, length(key) + 2)
            gsub(/^["'\'']|["'\'']$/, "", val)
            print val
            exit
        }
    ' /etc/os-release
}

detect_family() {
    local id="$1"
    local id_like="$2"
    local like_tokens=()
    if [[ -n "$id_like" ]]; then
        read -ra like_tokens <<< "$id_like"
    fi
    local token
    for token in "$id" "${like_tokens[@]}"; do
        case "${token,,}" in
            debian | ubuntu | linuxmint | pop | elementary | zorin | kali | neon)
                printf 'deb\n'
                return 0
                ;;
            fedora | rhel | centos | rocky | almalinux | nobara | bazzite)
                printf 'rpm\n'
                return 0
                ;;
            arch | endeavouros | manjaro | cachyos | garuda)
                printf 'arch\n'
                return 0
                ;;
        esac
    done
    return 1
}

check_glibc_version() {
    if ! command -v ldd > /dev/null 2>&1; then
        log_warn "ldd not found; skipping glibc version check"
        return 0
    fi
    local ldd_line major minor
    ldd_line="$(LC_ALL=C ldd --version 2>&1 | head -n 1 || true)"
    if [[ "$ldd_line" == *musl* ]]; then
        log_error "musl libc is not supported by prebuilt glibc packages. Build from source instead."
    fi
    if [[ "$ldd_line" =~ ([Gg][Ll][Ii][Bb][Cc]|[Gg][Nn][Uu]\ [Ll]ibc) ]]; then
        if [[ "$ldd_line" =~ ([0-9]+)\.([0-9]+)([^0-9.]|$) ]]; then
            major="${BASH_REMATCH[1]}"
            minor="${BASH_REMATCH[2]}"
            if (( 10#$major < MIN_GLIBC_MAJOR || (10#$major == MIN_GLIBC_MAJOR && 10#$minor < MIN_GLIBC_MINOR) )); then
                log_error "glibc ${major}.${minor} is older than required ${MIN_GLIBC_MAJOR}.${MIN_GLIBC_MINOR}. Prebuilt packages will not run here; build from source with 'make install' instead."
            fi
            log_info "glibc check OK (${major}.${minor} >= ${MIN_GLIBC_MAJOR}.${MIN_GLIBC_MINOR})"
            return 0
        fi
    fi
    log_warn "Could not parse glibc version from '${ldd_line}'; continuing"
}

check_environment() {
    local os arch
    os="$(uname -s)"
    [[ "$os" == "Linux" ]] || log_error "KorTerm only supports Linux (detected: ${os})"

    arch="$(uname -m)"
    if [[ "$arch" != "x86_64" ]]; then
        log_error "Prebuilt packages in ${REPO_BASE} are currently built for x86_64/amd64 (detected: ${arch}). Build from source with 'make install'."
    fi

    [[ -f /etc/os-release ]] || log_error "/etc/os-release not found; cannot detect Linux distribution"

    require_cmd curl
    require_cmd awk
    require_cmd install
    require_cmd gpg
    require_cmd gpgconf

    check_glibc_version

    if [[ "$EUID" -eq 0 ]]; then
        SUDO=""
    else
        if [[ "$DRY_RUN" != "1" ]]; then
            require_cmd sudo
        fi
        SUDO="sudo"
    fi
}

check_family_prereqs() {
    local family="$1"
    case "$family" in
        deb)
            require_cmd apt-get
            require_cmd dpkg
            local dpkg_arch
            dpkg_arch="$(dpkg --print-architecture)"
            [[ "$dpkg_arch" == "amd64" ]] \
                || log_error "Debian/Ubuntu packages require amd64 architecture (detected: ${dpkg_arch})"
            ;;
        rpm)
            if ! command -v dnf > /dev/null 2>&1; then
                if command -v rpm-ostree > /dev/null 2>&1; then
                    log_error "Atomic/ostree Fedora detected (no dnf). Write /etc/yum.repos.d/r4ven.repo manually and run 'rpm-ostree install korterm'."
                fi
                log_error "Required package manager 'dnf' is not installed"
            fi
            ;;
        arch)
            require_cmd pacman
            require_cmd pacman-key
            ;;
    esac
}

download_and_verify_key() {
    local key_out="$1"
    log_info "Downloading signing key from ${KEY_URL}"
    curl --proto '=https' --tlsv1.2 -fsSL "$KEY_URL" -o "$key_out"
    grep -qE '^-----BEGIN PGP PUBLIC KEY BLOCK-----\r?$' "$key_out" \
        || log_error "Downloaded key from ${KEY_URL} is not a valid ASCII-armored PGP key"

    local gnupg_home="${WORK_DIR}/gnupg"
    mkdir -m 700 -- "$gnupg_home"
    GNUPGHOME="$gnupg_home" gpg --batch --quiet --import "$key_out"

    local listing pub_count fpr bad_records
    listing="$(GNUPGHOME="$gnupg_home" gpg --batch --list-keys --with-colons)"
    pub_count="$(awk -F: '$1 == "pub" { c++ } END { print c + 0 }' <<< "$listing")"
    [[ "$pub_count" -eq 1 ]] \
        || log_error "Expected exactly 1 public key in ${KEY_URL}, found ${pub_count}"

    fpr="$(awk -F: '$1 == "fpr" { print $10; exit }' <<< "$listing")"
    [[ -n "$fpr" ]] || log_error "Failed to extract fingerprint from downloaded key"
    [[ "$fpr" == "$EXPECTED_KEY_FPR" ]] \
        || log_error "Signing key fingerprint mismatch: got ${fpr}, expected ${EXPECTED_KEY_FPR}"

    bad_records="$(awk -F: '($1 == "pub" || $1 == "sub") && $2 ~ /[erid]/ { print $1 ":" $2 }' <<< "$listing")"
    [[ -z "$bad_records" ]] \
        || log_error "Downloaded signing key ${fpr} has expired/revoked/invalid key records (${bad_records})"

    # Re-export only the verified key to prevent any trailing unverified payload
    local clean_key="${key_out}.clean"
    GNUPGHOME="$gnupg_home" gpg --batch --yes --armor --export "$EXPECTED_KEY_FPR" > "$clean_key"
    GNUPGHOME="$gnupg_home" gpgconf --kill all > /dev/null 2>&1 || true
    mv -f -- "$clean_key" "$key_out"

    log_info "Verified signing key fingerprint: ${fpr}"
}

confirm_action() {
    local family="$1"
    local action_desc="configure ${REPO_BASE} (${family}) and install korterm"
    if [[ "$REPO_ONLY" == "1" ]]; then
        action_desc="configure ${REPO_BASE} (${family})"
    fi
    if [[ "$DRY_RUN" == "1" || "$ASSUME_YES" == "1" ]]; then
        return 0
    fi
    if [[ ! -t 0 ]]; then
        log_error "Refusing to ${action_desc} non-interactively without --yes"
    fi
    local reply=""
    read -r -p "[install] Ready to ${action_desc}. Continue? [y/N] " reply
    case "$reply" in
        y | Y | yes | YES) ;;
        *)
            log_info "Cancelled by user"
            exit 0
            ;;
    esac
}

install_deb() {
    local key_file="$1"
    local sources_tmp="${WORK_DIR}/r4ven.sources"
    cat > "$sources_tmp" << EOF
Types: deb
URIs: ${REPO_BASE}/deb
Suites: stable
Components: main
Architectures: amd64
Signed-By: /etc/apt/keyrings/r4ven-pkgs.asc
EOF

    log_info "Configuring APT repository in /etc/apt/sources.list.d/r4ven.sources"
    run_root install -d -m 0755 /etc/apt/keyrings
    run_root install -m 0644 -- "$key_file" /etc/apt/keyrings/r4ven-pkgs.asc
    run_root install -m 0644 -- "$sources_tmp" /etc/apt/sources.list.d/r4ven.sources

    if [[ "$REPO_ONLY" == "1" ]]; then
        log_info "Repository configured. Install later with: sudo apt update && sudo apt install korterm"
        return 0
    fi

    log_info "Updating APT metadata and installing korterm"
    run_root apt-get update
    if [[ "$ASSUME_YES" == "1" ]]; then
        run_root apt-get install -y korterm
    else
        run_root apt-get install korterm
    fi
}

install_rpm() {
    local key_file="$1"
    local repo_tmp="${WORK_DIR}/r4ven.repo"
    cat > "$repo_tmp" << EOF
[r4ven]
name=r4ven.me packages
baseurl=${REPO_BASE}/rpm/\$basearch
enabled=1
gpgcheck=1
repo_gpgcheck=1
gpgkey=file:///etc/pki/rpm-gpg/RPM-GPG-KEY-r4ven
EOF

    log_info "Installing verified GPG key and configuring DNF repository in /etc/yum.repos.d/r4ven.repo"
    run_root install -d -m 0755 /etc/pki/rpm-gpg
    run_root install -m 0644 -- "$key_file" /etc/pki/rpm-gpg/RPM-GPG-KEY-r4ven
    run_root install -m 0644 -- "$repo_tmp" /etc/yum.repos.d/r4ven.repo

    if [[ "$REPO_ONLY" == "1" ]]; then
        log_info "Repository configured. Install later with: sudo dnf install korterm"
        return 0
    fi

    log_info "Installing korterm via dnf"
    if [[ "$ASSUME_YES" == "1" ]]; then
        run_root dnf install -y korterm
    else
        run_root dnf install korterm
    fi
}

install_arch() {
    local key_file="$1"

    log_info "Importing and signing key ${EXPECTED_KEY_FPR} in pacman keyring"
    run_root pacman-key --add "$key_file"
    run_root pacman-key --lsign-key "$EXPECTED_KEY_FPR"

    if grep -qx '\[r4ven\]' /etc/pacman.conf; then
        if grep -qxF "Server = ${REPO_BASE}/arch/\$arch" /etc/pacman.conf; then
            log_info "Repository [r4ven] is already configured in /etc/pacman.conf"
        else
            log_warn "[r4ven] already exists in /etc/pacman.conf with different settings; leaving /etc/pacman.conf untouched"
        fi
    else
        log_info "Adding [r4ven] repository to /etc/pacman.conf"
        if [[ "$DRY_RUN" == "1" ]]; then
            log_info "[dry-run] Would atomically append [r4ven] (${REPO_BASE}/arch/\$arch) to /etc/pacman.conf"
        else
            local append_tmp="${WORK_DIR}/pacman-r4ven.conf"
            cat > "$append_tmp" << EOF

[r4ven]
SigLevel = Required DatabaseRequired
Server = ${REPO_BASE}/arch/\$arch
EOF
            ETC_TMP="$(run_root mktemp /etc/pacman.conf.r4ven.XXXXXX)"
            run_root cp -- /etc/pacman.conf "$ETC_TMP"
            run_root tee -a "$ETC_TMP" < "$append_tmp" > /dev/null
            run_root chmod 0644 -- "$ETC_TMP"
            run_root mv -f -- "$ETC_TMP" /etc/pacman.conf
            ETC_TMP=""
        fi
    fi

    if [[ "$REPO_ONLY" == "1" ]]; then
        log_info "Repository configured. Install later with: sudo pacman -Syu --needed korterm"
        return 0
    fi

    log_info "Syncing pacman databases and installing korterm"
    if [[ "$ASSUME_YES" == "1" ]]; then
        run_root pacman -Syu --needed --noconfirm korterm
    else
        run_root pacman -Syu --needed korterm
    fi
}

main() {
    parse_args "$@"
    check_environment

    local distro_id distro_like pretty_name family
    distro_id="$(parse_os_release_field ID)"
    distro_like="$(parse_os_release_field ID_LIKE)"
    pretty_name="$(parse_os_release_field PRETTY_NAME)"
    pretty_name="${pretty_name:-${distro_id:-Linux}}"

    if ! family="$(detect_family "$distro_id" "$distro_like")"; then
        log_error "Unsupported distribution '${pretty_name}' (ID='${distro_id}', ID_LIKE='${distro_like}'). Install from GitHub Releases or build from source with 'make install'."
    fi
    log_info "Detected distribution: ${pretty_name} (package format: ${family})"
    check_family_prereqs "$family"

    WORK_DIR="$(mktemp -d)"
    local key_file="${WORK_DIR}/r4ven-pkgs.asc"
    download_and_verify_key "$key_file"

    confirm_action "$family"

    case "$family" in
        deb) install_deb "$key_file" ;;
        rpm) install_rpm "$key_file" ;;
        arch) install_arch "$key_file" ;;
    esac

    if [[ "$DRY_RUN" != "1" && "$REPO_ONLY" != "1" ]]; then
        if command -v korterm > /dev/null 2>&1; then
            log_info "Installed: $(korterm --version)"
        else
            log_warn "Package installation finished, but 'korterm' was not found in PATH"
        fi
    fi
}

main "$@"
