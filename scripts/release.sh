#!/usr/bin/env bash
# Stage, sign, tag, and publish KorTerm releases.
# Invoked by Makefile targets: sign, publish-public, publish-public-pkgs,
# publish-origin, publish-origin-pkgs, publish-pkgs, release.
set -Eeuo pipefail

# Only the API helper needs this credential, not git, GPG or build subprocesses.
forgejo_token="${FORGEJO_TOKEN:-}"
forgejo_public_token="${FORGEJO_PUBLIC_TOKEN:-}"
unset FORGEJO_TOKEN FORGEJO_PUBLIC_TOKEN

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" &> /dev/null && pwd -P)"
ROOT_DIR="$(cd "${SCRIPT_DIR}/.." &> /dev/null && pwd -P)"

VER="${VER:-}"
PKGS_DIR="${PKGS_DIR:-$(cd "${ROOT_DIR}/../.." &> /dev/null && pwd -P)/pkgs}"
PKGS_REPO="${PKGS_REPO:-apps/korterm}"
FORGEJO_HOST="${FORGEJO_HOST:-git.r4ven.me}"
ORIGIN_REMOTE="${ORIGIN_REMOTE:-origin}"
PUBLIC_REMOTE="${PUBLIC_REMOTE:-public}"
GITHUB_REPO="${GITHUB_REPO:-}"
RELEASE_BRANCH="${RELEASE_BRANCH:-main}"
ALLOW_ANY_BRANCH="${ALLOW_ANY_BRANCH:-0}"
ALLOW_NON_FORGEJO_ORIGIN="${ALLOW_NON_FORGEJO_ORIGIN:-0}"
DIST_DIR="${DIST_DIR:-${ROOT_DIR}/dist}"
DRY_RUN="${DRY_RUN:-0}"

# Optional overrides for signing (normally loaded from $(PKGS_DIR)/.local.mk)
KDBX="${KDBX:-}"
ENTRY="${ENTRY:-}"
ATTACH="${ATTACH:-}"
KDBX_PASS_CMD="${KDBX_PASS_CMD:-}"
PUBLIC_KEY="${PUBLIC_KEY:-}"
KEY_FILE="${KEY_FILE:-}"

SECRET_DIR=""
NOTES_FILE=""
CFG_TMP_FILE=""
BUNDLE_TMP_DIR=""

kill_gnupg_home() {
    local home_dir="$1"
    if [[ -d "$home_dir" ]]; then
        GNUPGHOME="$home_dir" gpgconf --kill all > /dev/null 2>&1 || true
    fi
}

cleanup() {
    trap - SIGINT SIGHUP SIGTERM SIGQUIT ERR EXIT
    [[ "$BASHPID" == "$$" ]] || return 0
    if [[ -n "$SECRET_DIR" && -d "$SECRET_DIR" ]]; then
        kill_gnupg_home "${SECRET_DIR}/gnupg-sign"
        kill_gnupg_home "${SECRET_DIR}/gnupg-pubcheck"
        kill_gnupg_home "${SECRET_DIR}/gnupg-verify"
        rm -rf "$SECRET_DIR"
    fi
    if [[ -n "$NOTES_FILE" && -f "$NOTES_FILE" ]]; then
        rm -f "$NOTES_FILE"
    fi
    if [[ -n "$CFG_TMP_FILE" && -f "$CFG_TMP_FILE" ]]; then
        rm -f "$CFG_TMP_FILE"
    fi
    if [[ -n "$BUNDLE_TMP_DIR" ]]; then
        rm -rf -- "$BUNDLE_TMP_DIR"
    fi
    return 0
}
# shellcheck disable=SC2154 # rc is assigned inside the trap string itself
trap 'rc=$?; cleanup; exit $rc' SIGINT SIGHUP SIGTERM SIGQUIT ERR EXIT

log_info() {
    printf '[release] %s\n' "$*"
}

log_warn() {
    printf '[release] WARN: %s\n' "$*" >&2
}

log_error() {
    printf '[release] ERROR: %s\n' "$*" >&2
    exit 1
}

usage() {
    cat << EOF
Usage: $(basename "$0") <command>

Commands:
  version               Print resolved release tag (vX.Y.Z)
  preflight             Validate version, git state, remotes, tools, and config
  prepare               Run preflight and commit version updates from VER if needed
  sign                  Collect dist packages for VER, sign with GPG, write SHA256SUMS
  publish-public        Push branch and tag to GitHub remote (${PUBLIC_REMOTE})
  publish-public-pkgs   Upload packages, signatures, SHA256SUMS, and key to GitHub Release
  publish-origin        Push branch and tag to Forgejo remote (${ORIGIN_REMOTE})
  publish-origin-pkgs   Upload verified packages, signatures, hashes, and key to Forgejo
  publish-pkgs          Sign and publish repositories via ${PKGS_DIR}
EOF
}

require_tool() {
    local tool="$1"
    command -v "$tool" > /dev/null 2>&1 || log_error "Required tool '${tool}' is not installed"
}

validate_safe_name() {
    local label="$1"
    local val="$2"
    [[ -n "$val" ]] || log_error "${label} must not be empty"
    [[ "$val" != -* && "$val" != *".."* ]] || log_error "Invalid ${label}: ${val}"
    [[ "$val" =~ ^[A-Za-z0-9._/-]+$ ]] || log_error "Invalid ${label}: ${val}"
}

validate_no_leading_dash() {
    local label="$1"
    local val="$2"
    [[ "$val" != -* ]] || log_error "${label} must not start with '-': ${val}"
}

validate_repo_slug() {
    local label="$1"
    local val="$2"
    [[ "$val" =~ ^[A-Za-z0-9._-]+/[A-Za-z0-9._-]+$ ]] \
        || log_error "Invalid ${label} '${val}' (expected owner/name)"
    local owner="${val%%/*}"
    local name="${val#*/}"
    [[ "$owner" != "." && "$owner" != ".." && "$name" != "." && "$name" != ".." ]] \
        || log_error "Invalid ${label} '${val}' (dot segments are not allowed)"
}

cargo_version() {
    local cargo_toml="${ROOT_DIR}/Cargo.toml"
    [[ -f "$cargo_toml" ]] || log_error "Cargo.toml not found at ${cargo_toml}"
    local ver
    ver="$(awk '
        BEGIN { in_ws = 0 }
        /^\[/ { in_ws = ($0 == "[workspace.package]"); next }
        in_ws && /^version[[:space:]]*=[[:space:]]*"/ {
            sub(/^[^"]*"/, "")
            sub(/".*$/, "")
            print
            exit
        }
    ' "$cargo_toml")"
    [[ -n "$ver" ]] || log_error "Failed to read [workspace.package] version from ${cargo_toml}"
    printf '%s\n' "$ver"
}

RAW_VER=""
TAG=""
RPM_VER=""
ARCH_VER=""
RELEASE_DIR=""

resolve_version() {
    local cfg_ver raw input
    local tilde='~'
    cfg_ver="$(cargo_version)"
    input="${VER:-$cfg_ver}"
    raw="${input#v}"
    [[ "$raw" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z][0-9A-Za-z._-]*)?$ ]] \
        || log_error "Invalid version '${input}'. Expected X.Y.Z or vX.Y.Z (optional -prerelease)"
    if [[ "$raw" != "$cfg_ver" && "${1:-}" != "prepare" ]]; then
        log_error "Requested version '${raw}' does not match Cargo.toml version '${cfg_ver}'. Use make release VER=v${raw} to update release metadata."
    fi
    RAW_VER="$raw"
    TAG="v${raw}"
    RPM_VER="${raw//-/$tilde}"
    ARCH_VER="${raw//-/_}"
    RELEASE_DIR="${DIST_DIR}/release-${TAG}"
}

resolve_push_branch() {
    if [[ -n "$RELEASE_BRANCH" ]]; then
        validate_safe_name "RELEASE_BRANCH" "$RELEASE_BRANCH"
    fi
    local cur
    cur="$(git -C "$ROOT_DIR" symbolic-ref --quiet --short HEAD 2> /dev/null || true)"
    [[ -n "$cur" ]] || log_error "HEAD is detached. Checkout a branch (expected '${RELEASE_BRANCH}') before releasing"
    if [[ "$ALLOW_ANY_BRANCH" != "1" && -n "$RELEASE_BRANCH" && "$cur" != "$RELEASE_BRANCH" ]]; then
        log_error "Current branch is '${cur}', expected '${RELEASE_BRANCH}'. Switch to '${RELEASE_BRANCH}' or pass ALLOW_ANY_BRANCH=1"
    fi
    printf '%s\n' "$cur"
}

ensure_clean_tracked() {
    local dirty
    dirty="$(git -C "$ROOT_DIR" status --porcelain --untracked-files=no)"
    if [[ -n "$dirty" ]]; then
        log_error "Working tree has uncommitted changes to tracked files. Commit or stash them first."
    fi
}

ensure_tag_consistent() {
    local create_if_missing="$1"
    local head_sha tag_sha
    head_sha="$(git -C "$ROOT_DIR" rev-parse HEAD)"
    if tag_sha="$(git -C "$ROOT_DIR" rev-parse -q --verify "refs/tags/${TAG}^{commit}" 2> /dev/null)"; then
        if [[ "$tag_sha" != "$head_sha" ]]; then
            log_error "Git tag '${TAG}' already exists at ${tag_sha:0:12}, which differs from HEAD ${head_sha:0:12}"
        fi
        return 0
    fi
    if [[ "$create_if_missing" == "1" ]]; then
        ensure_clean_tracked
        if [[ "$DRY_RUN" == "1" ]]; then
            log_info "[dry-run] Would create annotated git tag ${TAG} at ${head_sha:0:12}"
        else
            log_info "Creating annotated git tag ${TAG} at ${head_sha:0:12}"
            git -C "$ROOT_DIR" tag -a "$TAG" -m "Release ${TAG}"
        fi
    fi
}

check_origin_remote() {
    validate_safe_name "ORIGIN_REMOTE" "$ORIGIN_REMOTE"
    validate_repo_slug "PKGS_REPO" "$PKGS_REPO"
    local url
    url="$(git -C "$ROOT_DIR" remote get-url "$ORIGIN_REMOTE" 2> /dev/null)" \
        || log_error "Git remote '${ORIGIN_REMOTE}' is not configured"
    if [[ "$ALLOW_NON_FORGEJO_ORIGIN" != "1" ]]; then
        local escaped_host escaped_repo expected_re
        escaped_host="${FORGEJO_HOST//./\\.}"
        escaped_repo="${PKGS_REPO//./\\.}"
        expected_re="^(ssh://git@${escaped_host}(:[0-9]+)?/|git@${escaped_host}:|https://${escaped_host}/)${escaped_repo}(\\.git)?/?$"
        if [[ ! "$url" =~ $expected_re ]]; then
            log_error "Remote '${ORIGIN_REMOTE}' points to '${url}', expected ${FORGEJO_HOST}/${PKGS_REPO} (required by make publish-pkgs). Update it with: git remote set-url ${ORIGIN_REMOTE} ssh://git@${FORGEJO_HOST}/${PKGS_REPO}.git"
        fi
    fi
}

check_public_remote() {
    validate_safe_name "PUBLIC_REMOTE" "$PUBLIC_REMOTE"
    git -C "$ROOT_DIR" remote get-url "$PUBLIC_REMOTE" > /dev/null 2>&1 \
        || log_error "Git remote '${PUBLIC_REMOTE}' is not configured"
}

resolve_github_repo() {
    if [[ -n "$GITHUB_REPO" ]]; then
        validate_repo_slug "GITHUB_REPO" "$GITHUB_REPO"
        printf '%s\n' "$GITHUB_REPO"
        return 0
    fi
    local url slug
    url="$(git -C "$ROOT_DIR" remote get-url "$PUBLIC_REMOTE" 2> /dev/null)" \
        || log_error "Git remote '${PUBLIC_REMOTE}' is not configured"
    case "$url" in
        https://github.com/*)
            slug="${url#https://github.com/}"
            ;;
        ssh://git@github.com/*)
            slug="${url#ssh://git@github.com/}"
            ;;
        git@github.com:*)
            slug="${url#git@github.com:}"
            ;;
        *)
            log_error "Cannot derive GitHub owner/repo from remote '${PUBLIC_REMOTE}' (${url}); pass GITHUB_REPO=owner/name"
            ;;
    esac
    slug="${slug%.git}"
    validate_repo_slug "derived GitHub repo" "$slug"
    printf '%s\n' "$slug"
}

resolve_expected_public_key() {
    if [[ -n "$PUBLIC_KEY" ]]; then
        validate_no_leading_dash "PUBLIC_KEY" "$PUBLIC_KEY"
        [[ -f "$PUBLIC_KEY" && ! -L "$PUBLIC_KEY" ]] || log_error "PUBLIC_KEY must be a regular, non-symlink file"
        printf '%s\n' "$PUBLIC_KEY"
        return 0
    fi
    local default_pub="${PKGS_DIR}/keys/r4ven-pkgs.asc"
    if [[ -f "$default_pub" && ! -L "$default_pub" ]]; then
        printf '%s\n' "$default_pub"
        return 0
    fi
    return 1
}

load_pkgs_sign_config() {
    [[ -d "$PKGS_DIR" && -f "${PKGS_DIR}/Makefile" ]] \
        || log_error "pkgs directory not found at ${PKGS_DIR}. Set PKGS_DIR=/path/to/pkgs"

    if [[ -z "$PUBLIC_KEY" ]]; then
        PUBLIC_KEY="${PKGS_DIR}/keys/r4ven-pkgs.asc"
    fi
    validate_no_leading_dash "PUBLIC_KEY" "$PUBLIC_KEY"
    [[ -f "$PUBLIC_KEY" && ! -L "$PUBLIC_KEY" ]] || log_error "Public GPG key not found at ${PUBLIC_KEY}"

    if [[ -n "$KEY_FILE" ]]; then
        validate_no_leading_dash "KEY_FILE" "$KEY_FILE"
        [[ -f "$KEY_FILE" && ! -L "$KEY_FILE" ]] || log_error "KEY_FILE '${KEY_FILE}' not found"
        return 0
    fi

    if [[ -z "$KDBX" || -z "$ENTRY" ]]; then
        local cfg_kdbx="" cfg_entry="" cfg_attach="" cfg_pass_cmd=""
        local make_snippet
        make_snippet=$'export _KT_KDBX := $(KDBX)\nexport _KT_ENTRY := $(ENTRY)\nexport _KT_ATTACH := $(ATTACH)\nexport _KT_KDBX_PASS_CMD := $(KDBX_PASS_CMD)\nprint-korterm-sign-cfg:\n\t@printf "%s\\0%s\\0%s\\0%s\\0" "$$_KT_KDBX" "$$_KT_ENTRY" "$$_KT_ATTACH" "$$_KT_KDBX_PASS_CMD"\n'
        CFG_TMP_FILE="$(mktemp)"
        make --no-print-directory -C "$PKGS_DIR" -f Makefile -f - print-korterm-sign-cfg <<< "$make_snippet" > "$CFG_TMP_FILE" \
            || log_error "Failed to read signing configuration from ${PKGS_DIR}"
        {
            IFS= read -r -d '' cfg_kdbx || true
            IFS= read -r -d '' cfg_entry || true
            IFS= read -r -d '' cfg_attach || true
            IFS= read -r -d '' cfg_pass_cmd || true
        } < "$CFG_TMP_FILE"
        rm -f "$CFG_TMP_FILE"
        CFG_TMP_FILE=""
        [[ -n "$KDBX" ]] || KDBX="$cfg_kdbx"
        [[ -n "$ENTRY" ]] || ENTRY="$cfg_entry"
        [[ -n "$ATTACH" ]] || ATTACH="$cfg_attach"
        [[ -n "$KDBX_PASS_CMD" ]] || KDBX_PASS_CMD="$cfg_pass_cmd"
    fi
    ATTACH="${ATTACH:-r4ven-pkgs.private.asc}"

    [[ -n "$KDBX" ]] || log_error "KDBX is not set (configure ${PKGS_DIR}/.local.mk or pass KDBX=...)"
    validate_no_leading_dash "KDBX" "$KDBX"
    [[ -f "$KDBX" ]] || log_error "KeePassXC database '${KDBX}' not found"
    [[ -n "$ENTRY" ]] || log_error "ENTRY is not set (configure ${PKGS_DIR}/.local.mk or pass ENTRY=...)"
    validate_no_leading_dash "ENTRY" "$ENTRY"
    validate_no_leading_dash "ATTACH" "$ATTACH"
}

kp() {
    if [[ -n "$KDBX_PASS_CMD" ]]; then
        bash -c "$KDBX_PASS_CMD" | keepassxc-cli "$@"
    else
        keepassxc-cli "$@"
    fi
}

collect_dist_packages() {
    local -n _out_pkgs="$1"
    local deb_glob rpm_glob arch_glob
    local debs=() rpms=() archs=()
    shopt -s nullglob
    debs=("${DIST_DIR}/korterm_${RAW_VER}_"*.deb)
    rpms=("${DIST_DIR}/korterm-${RPM_VER}-1."*.rpm)
    archs=("${DIST_DIR}/korterm-${ARCH_VER}-1-"*.pkg.tar.zst)
    shopt -u nullglob

    deb_glob="korterm_${RAW_VER}_*.deb"
    rpm_glob="korterm-${RPM_VER}-1.*.rpm"
    arch_glob="korterm-${ARCH_VER}-1-*.pkg.tar.zst"

    [[ "${#debs[@]}" -gt 0 ]] || log_error "No .deb package matching ${deb_glob} found in ${DIST_DIR}. Run 'make packages' first."
    [[ "${#rpms[@]}" -gt 0 ]] || log_error "No .rpm package matching ${rpm_glob} found in ${DIST_DIR}. Run 'make packages' first."
    [[ "${#archs[@]}" -gt 0 ]] || log_error "No Arch package matching ${arch_glob} found in ${DIST_DIR}. Run 'make packages' first."

    _out_pkgs=("${debs[@]}" "${rpms[@]}" "${archs[@]}")
    local f base
    for f in "${_out_pkgs[@]}"; do
        [[ -f "$f" && ! -L "$f" ]] || log_error "Package path is not a regular file (symlinks are rejected): ${f}"
        base="$(basename "$f")"
        [[ "$base" =~ ^[A-Za-z0-9][A-Za-z0-9+._~-]*$ ]] \
            || log_error "Invalid package filename: ${base}"
    done
}

gpg_verify_strict() {
    local home_dir="$1"
    local sig_file="$2"
    local data_file="$3"
    local status_out
    if ! status_out="$(GNUPGHOME="$home_dir" gpg --batch --status-fd 1 --verify "$sig_file" "$data_file" 2> /dev/null)"; then
        return 1
    fi
    grep -q '^\[GNUPG:\] GOODSIG ' <<< "$status_out" || return 1
    grep -q '^\[GNUPG:\] VALIDSIG ' <<< "$status_out" || return 1
    if grep -qE '^\[GNUPG:\] (EXPKEYSIG|EXPSIG|REVKEYSIG|BADSIG|ERRSIG) ' <<< "$status_out"; then
        return 1
    fi
    return 0
}

verify_release_bundle() {
    [[ -d "$RELEASE_DIR" && ! -L "$RELEASE_DIR" ]] \
        || log_error "Release bundle directory ${RELEASE_DIR} not found. Run 'make sign' first."
    [[ -f "${RELEASE_DIR}/SHA256SUMS" && ! -L "${RELEASE_DIR}/SHA256SUMS" ]] \
        || log_error "Missing ${RELEASE_DIR}/SHA256SUMS. Run 'make sign' first."
    [[ -f "${RELEASE_DIR}/SHA256SUMS.asc" && ! -L "${RELEASE_DIR}/SHA256SUMS.asc" ]] \
        || log_error "Missing ${RELEASE_DIR}/SHA256SUMS.asc. Run 'make sign' first."
    [[ -f "${RELEASE_DIR}/r4ven-pkgs.asc" && ! -L "${RELEASE_DIR}/r4ven-pkgs.asc" ]] \
        || log_error "Missing ${RELEASE_DIR}/r4ven-pkgs.asc. Run 'make sign' first."

    local expected_pub_key=""
    if expected_pub_key="$(resolve_expected_public_key)"; then
        cmp -s -- "${RELEASE_DIR}/r4ven-pkgs.asc" "$expected_pub_key" \
            || log_error "${RELEASE_DIR}/r4ven-pkgs.asc does not match expected public key ${expected_pub_key}"
    fi

    local debs=() rpms=() archs=()
    shopt -s nullglob
    debs=("${RELEASE_DIR}/korterm_${RAW_VER}_"*.deb)
    rpms=("${RELEASE_DIR}/korterm-${RPM_VER}-1."*.rpm)
    archs=("${RELEASE_DIR}/korterm-${ARCH_VER}-1-"*.pkg.tar.zst)
    shopt -u nullglob

    [[ "${#debs[@]}" -gt 0 ]] || log_error "No .deb package in ${RELEASE_DIR}"
    [[ "${#rpms[@]}" -gt 0 ]] || log_error "No .rpm package in ${RELEASE_DIR}"
    [[ "${#archs[@]}" -gt 0 ]] || log_error "No Arch package in ${RELEASE_DIR}"

    local pkgs=("${debs[@]}" "${rpms[@]}" "${archs[@]}")
    local pkg_basenames=()
    local p
    for p in "${pkgs[@]}"; do
        [[ -f "$p" && ! -L "$p" ]] || log_error "Release package is not a regular file: ${p}"
        [[ -f "${p}.asc" && ! -L "${p}.asc" ]] || log_error "Missing detached signature ${p}.asc"
        pkg_basenames+=("$(basename "$p")")
    done

    local expected_list manifest_list
    expected_list="$(printf '%s\n' "${pkg_basenames[@]}" | LC_ALL=C sort)"
    manifest_list="$(awk '{ if (NF != 2) exit 1; print $2 }' "${RELEASE_DIR}/SHA256SUMS" | LC_ALL=C sort)" \
        || log_error "Invalid format in ${RELEASE_DIR}/SHA256SUMS"
    [[ "$manifest_list" == "$expected_list" ]] \
        || log_error "${RELEASE_DIR}/SHA256SUMS file list does not match the staged packages"

    [[ -d /dev/shm && -w /dev/shm ]] || log_error "/dev/shm is not writable"
    if [[ -z "$SECRET_DIR" ]]; then
        SECRET_DIR="$(mktemp -d /dev/shm/korterm_sign.XXXXXX)"
        chmod 700 "$SECRET_DIR"
    fi
    local verify_home="${SECRET_DIR}/gnupg-verify"
    kill_gnupg_home "$verify_home"
    rm -rf "$verify_home"
    mkdir -m 700 "$verify_home"

    GNUPGHOME="$verify_home" gpg --batch --quiet --import "${RELEASE_DIR}/r4ven-pkgs.asc"
    gpg_verify_strict "$verify_home" "${RELEASE_DIR}/SHA256SUMS.asc" "${RELEASE_DIR}/SHA256SUMS" \
        || log_error "SHA256SUMS.asc failed strict GPG verification against r4ven-pkgs.asc"
    for p in "${pkgs[@]}"; do
        gpg_verify_strict "$verify_home" "${p}.asc" "$p" \
            || log_error "$(basename "$p").asc failed strict GPG verification against r4ven-pkgs.asc"
    done
    kill_gnupg_home "$verify_home"
    (cd "$RELEASE_DIR" && sha256sum --check --quiet SHA256SUMS) \
        || log_error "SHA256SUMS check failed in ${RELEASE_DIR}"
}

build_release_notes() {
    local out_file="$1"
    local changelog="${ROOT_DIR}/CHANGELOG.md"
    local section=""
    if [[ -f "$changelog" ]]; then
        section="$(awk -v ver="$RAW_VER" '
            $1 == "##" && $2 == ver { in_sec = 1; next }
            in_sec && $1 == "##" { exit }
            in_sec { print }
        ' "$changelog")"
    fi
    {
        if [[ -n "$section" ]]; then
            printf '%s\n\n' "$section"
        else
            printf 'KorTerm %s release.\n\n' "$TAG"
        fi
        cat << 'EOF'
### Package repositories

Signed `deb`, `rpm`, and Arch repositories are available at https://pkgs.r4ven.me/.

### Verify release artifacts

```bash
gpg --import r4ven-pkgs.asc
gpg --verify SHA256SUMS.asc SHA256SUMS
sha256sum -c SHA256SUMS --ignore-missing
```
EOF
    } > "$out_file"
}

run_forgejo_helper() {
    case "${FORGEJO_HOST,,}" in
        git.r4ven.me)
            FORGEJO_PUBLIC_TOKEN="$forgejo_public_token" python3 "${SCRIPT_DIR}/publish-forgejo.py" "$@"
            ;;
        forgejo.r4ven.lan)
            FORGEJO_TOKEN="$forgejo_token" python3 "${SCRIPT_DIR}/publish-forgejo.py" "$@"
            ;;
        *) log_error "No credential mapping for FORGEJO_HOST" ;;
    esac
}

cmd_version() {
    resolve_version
    printf '%s\n' "$TAG"
}

cmd_preflight() {
    resolve_version "${1:-}"
    validate_repo_slug "PKGS_REPO" "$PKGS_REPO"
    local tool
    for tool in git cargo docker gpg gpgconf sha256sum gh rsync curl jq python3 awk cmp; do
        require_tool "$tool"
    done
    if [[ -z "$KEY_FILE" ]]; then
        require_tool keepassxc-cli
    fi
    ensure_clean_tracked
    resolve_push_branch > /dev/null
    ensure_tag_consistent 0
    check_public_remote
    check_origin_remote
    resolve_github_repo > /dev/null
    load_pkgs_sign_config
    if [[ "$DRY_RUN" != "1" ]]; then
        run_forgejo_helper --check --host "$FORGEJO_HOST" --repo "$PKGS_REPO"
        gh auth status > /dev/null 2>&1 \
            || log_error "GitHub CLI is not authenticated. Run 'gh auth login' first."
    fi
    log_info "Preflight OK for ${TAG} (branch: $(resolve_push_branch), github: $(resolve_github_repo), pkgs repo: ${PKGS_REPO})"
}

cmd_prepare() {
    cmd_preflight prepare
    local current
    current="$(cargo_version)"
    [[ "$RAW_VER" != "$current" ]] || return 0
    if [[ "$DRY_RUN" == "1" ]]; then
        log_info "[dry-run] Would commit release metadata for ${TAG}"
        return 0
    fi
    python3 "${SCRIPT_DIR}/bump-release.py" "$ROOT_DIR" "$current" "$RAW_VER"
    git -C "$ROOT_DIR" diff --check
    GIT_EDITOR=true git -C "$ROOT_DIR" commit -m "Release ${TAG}" -- \
        Cargo.toml Cargo.lock CHANGELOG.md data/me.r4ven.KorTerm.metainfo.xml data/korterm.1
    ensure_clean_tracked
}

cmd_sign() {
    resolve_version
    require_tool gpg
    require_tool gpgconf
    require_tool sha256sum
    require_tool cmp
    if [[ -z "$KEY_FILE" ]]; then
        require_tool keepassxc-cli
    fi
    load_pkgs_sign_config

    local src_pkgs=()
    collect_dist_packages src_pkgs

    if [[ "$DRY_RUN" == "1" ]]; then
        log_info "[dry-run] Would sign ${#src_pkgs[@]} package(s) into ${RELEASE_DIR} using ${PUBLIC_KEY}"
        return 0
    fi

    [[ -d /dev/shm && -w /dev/shm ]] || log_error "/dev/shm is not writable (refusing to store private keys on disk)"
    SECRET_DIR="$(mktemp -d /dev/shm/korterm_sign.XXXXXX)"
    chmod 700 "$SECRET_DIR"

    local priv_key="${SECRET_DIR}/private.asc"
    if [[ -n "$KEY_FILE" ]]; then
        install -m 600 "$KEY_FILE" "$priv_key"
    else
        log_info "Exporting GPG signing key from KeePassXC (${ENTRY})"
        kp attachment-export -q "$KDBX" "$ENTRY" "$ATTACH" "$priv_key"
        chmod 600 "$priv_key"
    fi

    local sign_home="${SECRET_DIR}/gnupg-sign"
    local pub_check_home="${SECRET_DIR}/gnupg-pubcheck"
    mkdir -m 700 "$sign_home" "$pub_check_home"

    GNUPGHOME="$sign_home" gpg --batch --quiet --import "$priv_key"
    GNUPGHOME="$pub_check_home" gpg --batch --quiet --import "$PUBLIC_KEY"

    local sec_fpr pub_fpr
    sec_fpr="$(GNUPGHOME="$sign_home" gpg --batch --list-secret-keys --with-colons | awk -F: '/^fpr:/ {print $10; exit}')"
    pub_fpr="$(GNUPGHOME="$pub_check_home" gpg --batch --list-keys --with-colons | awk -F: '/^fpr:/ {print $10; exit}')"
    kill_gnupg_home "$pub_check_home"
    rm -rf "$pub_check_home"

    [[ -n "$sec_fpr" ]] || log_error "No secret key found in exported GPG key"
    [[ -n "$pub_fpr" ]] || log_error "No public key found in ${PUBLIC_KEY}"
    [[ "$sec_fpr" == "$pub_fpr" ]] \
        || log_error "Private key fingerprint (${sec_fpr}) does not match ${PUBLIC_KEY} (${pub_fpr})"

    rm -rf "$RELEASE_DIR"
    mkdir -p "$RELEASE_DIR"

    local pkg_names=()
    local src base dst
    for src in "${src_pkgs[@]}"; do
        base="$(basename "$src")"
        dst="${RELEASE_DIR}/${base}"
        install -m 644 "$src" "$dst"
        pkg_names+=("$base")
        GNUPGHOME="$sign_home" gpg --batch --yes --pinentry-mode loopback --passphrase '' \
            --local-user "$sec_fpr" --armor --detach-sign --output "${dst}.asc" "$dst"
    done

    mapfile -t pkg_names < <(printf '%s\n' "${pkg_names[@]}" | LC_ALL=C sort)
    (cd "$RELEASE_DIR" && sha256sum -- "${pkg_names[@]}" > SHA256SUMS)
    GNUPGHOME="$sign_home" gpg --batch --yes --pinentry-mode loopback --passphrase '' \
        --local-user "$sec_fpr" --armor --detach-sign --output "${RELEASE_DIR}/SHA256SUMS.asc" "${RELEASE_DIR}/SHA256SUMS"
    install -m 644 "$PUBLIC_KEY" "${RELEASE_DIR}/r4ven-pkgs.asc"

    # Kill daemons and wipe private key material immediately after signing
    kill_gnupg_home "$sign_home"
    rm -rf "$priv_key" "$sign_home"

    verify_release_bundle
    log_info "Signed and verified ${#pkg_names[@]} package(s) in ${RELEASE_DIR}"
}

cmd_publish_public() {
    resolve_version
    require_tool git
    require_tool gh
    check_public_remote
    resolve_github_repo > /dev/null
    ensure_clean_tracked
    local branch
    branch="$(resolve_push_branch)"
    ensure_tag_consistent 1

    if [[ "$DRY_RUN" == "1" ]]; then
        log_info "[dry-run] Would push branch '${branch}' and tag '${TAG}' to '${PUBLIC_REMOTE}'"
        return 0
    fi

    log_info "Pushing branch '${branch}' and tag '${TAG}' to '${PUBLIC_REMOTE}'"
    git -C "$ROOT_DIR" -c credential.helper= -c credential.helper='!gh auth git-credential' push \
        --atomic "$PUBLIC_REMOTE" "HEAD:refs/heads/${branch}" "refs/tags/${TAG}"
}

cmd_publish_public_pkgs() {
    local destination="${1:-GitHub}"
    resolve_version
    if [[ "$destination" == "Forgejo" ]]; then
        require_tool python3
        require_tool git
        check_origin_remote
        # Pin verification to the configured key, not merely the key in the bundle.
        resolve_expected_public_key > /dev/null \
            || log_error "Set PUBLIC_KEY to the trusted signing public key before publishing"
    else
        require_tool gh
    fi
    require_tool gpg
    require_tool gpgconf
    require_tool sha256sum
    require_tool cmp

    local repo
    if [[ "$destination" == "Forgejo" ]]; then
        repo="${FORGEJO_HOST}/${PKGS_REPO}"
    else
        repo="$(resolve_github_repo)"
    fi

    local assets=()
    if [[ "$DRY_RUN" == "1" && ! -d "$RELEASE_DIR" ]]; then
        local src_pkgs=() p
        collect_dist_packages src_pkgs
        for p in "${src_pkgs[@]}"; do
            assets+=("$(basename "$p")" "$(basename "$p").asc")
        done
        assets+=("SHA256SUMS" "SHA256SUMS.asc" "r4ven-pkgs.asc")
        log_info "[dry-run] Would publish ${destination} release ${TAG} to ${repo} with ${#assets[@]} assets (pending sign):"
        printf '  - %s\n' "${assets[@]}"
        return 0
    fi

    if [[ "$destination" == "Forgejo" ]]; then
        # Verify and upload a private snapshot so the source bundle cannot change mid-upload.
        [[ -d "$RELEASE_DIR" && ! -L "$RELEASE_DIR" ]] || log_error "Run make sign first"
        BUNDLE_TMP_DIR="$(mktemp -d)"
        cp -a -- "$RELEASE_DIR/." "$BUNDLE_TMP_DIR/"
        RELEASE_DIR="$BUNDLE_TMP_DIR"
    fi
    verify_release_bundle

    local f
    shopt -s nullglob
    for f in \
        "${RELEASE_DIR}/korterm_${RAW_VER}_"*.deb \
        "${RELEASE_DIR}/korterm-${RPM_VER}-1."*.rpm \
        "${RELEASE_DIR}/korterm-${ARCH_VER}-1-"*.pkg.tar.zst; do
        assets+=("$f" "${f}.asc")
    done
    shopt -u nullglob
    assets+=("${RELEASE_DIR}/SHA256SUMS" "${RELEASE_DIR}/SHA256SUMS.asc" "${RELEASE_DIR}/r4ven-pkgs.asc")

    NOTES_FILE="$(mktemp)"
    build_release_notes "$NOTES_FILE"

    if [[ "$DRY_RUN" == "1" ]]; then
        log_info "[dry-run] Would publish ${destination} release ${TAG} to ${repo} with ${#assets[@]} assets:"
        printf '  - %s\n' "${assets[@]##*/}"
        return 0
    fi

    if [[ "$destination" == "Forgejo" ]]; then
        run_forgejo_helper --host "$FORGEJO_HOST" --repo "$PKGS_REPO" \
            --tag "$TAG" --notes "$NOTES_FILE" "${assets[@]}"
        return 0
    fi

    gh auth status > /dev/null 2>&1 \
        || log_error "GitHub CLI is not authenticated. Run 'gh auth login' first."

    local gh_flags=(--title "$TAG" --notes-file "$NOTES_FILE")
    if [[ "$RAW_VER" == *-* ]]; then
        gh_flags+=(--prerelease)
    fi

    if gh release view "$TAG" --repo "$repo" > /dev/null 2>&1; then
        log_info "Updating existing GitHub release ${TAG} on ${repo}"
        gh release upload "$TAG" --repo "$repo" --clobber "${assets[@]}"
        gh release edit "$TAG" --repo "$repo" "${gh_flags[@]}"
    else
        log_info "Creating GitHub release ${TAG} on ${repo}"
        gh release create "$TAG" --repo "$repo" "${gh_flags[@]}" "${assets[@]}"
    fi
}

cmd_publish_origin() {
    resolve_version
    require_tool git
    check_origin_remote
    ensure_clean_tracked
    local branch
    branch="$(resolve_push_branch)"
    ensure_tag_consistent 1

    if [[ "$DRY_RUN" == "1" ]]; then
        log_info "[dry-run] Would push branch '${branch}' and tag '${TAG}' to '${ORIGIN_REMOTE}'"
        return 0
    fi

    log_info "Pushing branch '${branch}' and tag '${TAG}' to '${ORIGIN_REMOTE}'"
    git -C "$ROOT_DIR" push --atomic "$ORIGIN_REMOTE" "HEAD:refs/heads/${branch}" "refs/tags/${TAG}"
}

cmd_publish_pkgs() {
    resolve_version
    [[ -d "$PKGS_DIR" && -f "${PKGS_DIR}/Makefile" ]] \
        || log_error "pkgs directory not found at ${PKGS_DIR}. Set PKGS_DIR=/path/to/pkgs"
    validate_repo_slug "PKGS_REPO" "$PKGS_REPO"

    if [[ "$DRY_RUN" == "1" && ! -d "$RELEASE_DIR" ]]; then
        local src_pkgs=()
        collect_dist_packages src_pkgs
        log_info "[dry-run] Would run: make -C '${PKGS_DIR}' release SRC='${RELEASE_DIR}' REPO='${PKGS_REPO}' TAG='${TAG}'"
        return 0
    fi

    verify_release_bundle

    if [[ "$DRY_RUN" == "1" ]]; then
        log_info "[dry-run] Would run: make -C '${PKGS_DIR}' release SRC='${RELEASE_DIR}' REPO='${PKGS_REPO}' TAG='${TAG}'"
        return 0
    fi

    [[ -n "$forgejo_token" ]] || log_error "FORGEJO_TOKEN must be set in the environment to publish package repositories"

    log_info "Publishing packages to pkgs.r4ven.me via ${PKGS_DIR} (${PKGS_REPO} ${TAG})"
    # Override legacy .local.mk token commands without putting credentials in argv.
    # The public Forgejo token stays private to this process and is never forwarded.
    KORTERM_PKGS_FORGEJO_TOKEN="$forgejo_token" \
        make -C "$PKGS_DIR" release "SRC=${RELEASE_DIR}" "REPO=${PKGS_REPO}" "TAG=${TAG}" \
        'FORGEJO_TOKEN_CMD=printenv KORTERM_PKGS_FORGEJO_TOKEN'
}

main() {
    local cmd="${1:-}"
    case "$cmd" in
        version) cmd_version ;;
        preflight) cmd_preflight ;;
        prepare) cmd_prepare ;;
        sign) cmd_sign ;;
        publish-public) cmd_publish_public ;;
        publish-public-pkgs) cmd_publish_public_pkgs ;;
        publish-origin) cmd_publish_origin ;;
        publish-origin-pkgs) cmd_publish_public_pkgs Forgejo ;;
        publish-pkgs) cmd_publish_pkgs ;;
        -h | --help | "")
            usage
            [[ -n "$cmd" ]] || exit 1
            ;;
        *)
            log_error "Unknown command: ${cmd}"
            ;;
    esac
}

main "$@"
