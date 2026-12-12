#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")" && pwd -P)"
cd "$ROOT"

MACOS_MIN="14.0"
RUST_FLOOR="1.85"
CLT_TIMEOUT="${RUSTYBOT_CLT_TIMEOUT:-1800}"

DRY_RUN=0
FORCE_USER=0
PREREQ_OK=1

TMP_DIR=""
STAGE_PATH=""
OLD_PATH=""
NEW_PLACED=0
DEST=""
DEST_ROOT=""
PIDS=""

step() { printf '==> %s\n' "$*"; }
info() { printf '    %s\n' "$*"; }
warn() { printf 'warning: %s\n' "$*" >&2; }
fail() { printf 'error: %s\n' "$*" >&2; exit 1; }

usage() {
    cat <<'EOF'
Usage: ./install.sh [--dry-run] [--user] [--help]

Checks the macOS build prerequisites, builds Rustybot, and installs it.

  --dry-run   Check prerequisites and print the plan; make no changes.
  --user      Install to ~/Applications even if /Applications is writable.
  --help      Show this help.

Destinations:
  /Applications/Rustybot.app when /Applications is writable,
  otherwise ~/Applications/Rustybot.app.

Environment:
  RUSTYBOT_CLT_TIMEOUT   Seconds to wait for Command Line Tools (default 1800).
  RUSTYBOT_SKIP_RUSTUP   With no rustup, never bootstrap rustup; use only an
                         existing Rust and fail if it is missing/too old
                         (1 = enable).
  CARGO_HOME/RUSTUP_HOME Respected for an existing or newly installed toolchain.

Exit codes: 0 success, 1 failure, 2 usage error, 3 dry-run with missing
prerequisites. The installer never uses sudo, never opens the app, and never
runs rustup update or cargo update.
EOF
}

cleanup() {
    rc=$?
    if [ -n "${OLD_PATH:-}" ] && [ -e "$OLD_PATH" ]; then
        if [ "${NEW_PLACED:-0}" -eq 1 ] && [ -n "${DEST:-}" ] && [ -e "$DEST" ]; then
            rm -rf "$DEST" || true
        fi
        if [ -n "${DEST:-}" ]; then
            mv "$OLD_PATH" "$DEST" 2>/dev/null || true
        fi
    fi
    [ -n "${STAGE_PATH:-}" ] && rm -rf "$STAGE_PATH" || true
    [ -n "${TMP_DIR:-}" ] && rm -rf "$TMP_DIR" || true
    exit "$rc"
}
trap cleanup EXIT
trap 'exit 130' INT TERM

version_ge() {
    # $1 have, $2 need; succeeds when have >= need.
    awk -v have="$1" -v need="$2" 'BEGIN {
        n = split(have, a, ".");
        m = split(need, b, ".");
        for (i = 1; i <= 3; i++) {
            x = (i <= n ? a[i] + 0 : 0);
            y = (i <= m ? b[i] + 0 : 0);
            if (x > y) exit 0;
            if (x < y) exit 1;
        }
        exit 0;
    }'
}

while [ $# -gt 0 ]; do
    case "$1" in
        --dry-run) DRY_RUN=1 ;;
        --user) FORCE_USER=1 ;;
        -h|--help) usage; exit 0 ;;
        --) shift; break ;;
        *) printf 'error: unknown option: %s\n' "$1" >&2; usage >&2; exit 2 ;;
    esac
    shift
done
[ $# -eq 0 ] || fail "unexpected argument: $1"

[ -n "${HOME:-}" ] || fail "HOME is not set"
[ "$(id -u)" -ne 0 ] || fail "Do not run this installer with sudo/root; run it as your normal user. The installer never uses sudo."

[ -f "$ROOT/Cargo.toml" ] || fail "run this script from the Rustybot repository"
[ -f "$ROOT/scripts/build-app.sh" ] || fail "missing scripts/build-app.sh"

# ---------------------------------------------------------------- macOS / Xcode

MACOS_VERSION="$(sw_vers -productVersion 2>/dev/null || true)"
[ -n "$MACOS_VERSION" ] || fail "could not determine the macOS version (sw_vers)"
version_ge "$MACOS_VERSION" "$MACOS_MIN" \
    || fail "macOS $MACOS_MIN or newer is required; found $MACOS_VERSION"
step "macOS $MACOS_VERSION (minimum $MACOS_MIN)"

if [ -n "${DEVELOPER_DIR:-}" ] && [ ! -d "$DEVELOPER_DIR" ]; then
    warn "DEVELOPER_DIR points to a missing directory; ignoring it for this run"
    unset DEVELOPER_DIR
fi

clt_ready() {
    dev="$(xcode-select -p 2>/dev/null || true)"
    [ -n "$dev" ] && [ -d "$dev" ] || return 1
    sdk="$(xcrun --sdk macosx --show-sdk-path 2>/dev/null || true)"
    [ -n "$sdk" ] && [ -d "$sdk" ] || return 1
    xcrun --find swiftc >/dev/null 2>&1 || return 1
    return 0
}

if ! clt_ready; then
    step "Command Line Tools are missing or incomplete"
    info "xcode-select -p: $(xcode-select -p 2>/dev/null || echo '<unset>')"
    if [ "$DRY_RUN" -eq 1 ]; then
        info "would run: xcode-select --install, then wait up to ${CLT_TIMEOUT}s"
        PREREQ_OK=0
    else
        [ -t 0 ] || fail "a GUI dialog is required; run this installer from a local Terminal, or install Command Line Tools manually and re-run"
        xcode-select --install 2>/dev/null \
            || warn "xcode-select --install reported an error (already installed or in progress)"
        info "A macOS dialog should appear. Choose Install (not Get Xcode) and wait."
        info "This can take several minutes; set RUSTYBOT_CLT_TIMEOUT to wait longer."
        start=$SECONDS
        i=0
        while ! clt_ready; do
            if [ $((SECONDS - start)) -ge "$CLT_TIMEOUT" ]; then
                fail "Command Line Tools did not finish within ${CLT_TIMEOUT}s. Finish the dialog or run 'xcode-select --install', then re-run. If xcode-select -p points at an incomplete Xcode, run: sudo xcode-select -s /Library/Developer/CommandLineTools"
            fi
            i=$((i + 1))
            [ $((i % 12)) -ne 0 ] || info "still waiting for Command Line Tools..."
            sleep 5
        done
        step "Command Line Tools are ready"
    fi
fi

check_cmd() {
    command -v "$1" >/dev/null 2>&1 && return 0
    if [ "$DRY_RUN" -eq 1 ]; then
        warn "missing required tool: $1"
        PREREQ_OK=0
        return 0
    fi
    fail "missing required tool: $1"
}

check_xcrun_tool() {
    xcrun --find "$1" >/dev/null 2>&1 && return 0
    if [ "$DRY_RUN" -eq 1 ]; then
        warn "xcrun cannot find $1"
        PREREQ_OK=0
        return 0
    fi
    fail "xcrun cannot find $1; check xcode-select -p"
}

for tool in codesign plutil otool ditto sips iconutil xcrun curl pgrep awk sed head find sw_vers; do
    check_cmd "$tool"
done

if clt_ready; then
    check_xcrun_tool swiftc
    check_xcrun_tool swift
    if ! xcrun swift --version >/dev/null 2>&1; then
        if [ "$DRY_RUN" -eq 1 ]; then
            warn "swift --version failed; check Command Line Tools or the Xcode license"
            PREREQ_OK=0
        else
            fail "swift --version failed; check Command Line Tools or the Xcode license"
        fi
    fi
elif [ "$DRY_RUN" -eq 0 ]; then
    fail "Command Line Tools are not ready"
fi
info "Full Xcode is not required; only swift build is used (not swift test)."

# ------------------------------------------------------------------------- Rust

CARGO_BIN="${CARGO_HOME:-$HOME/.cargo}/bin"
case ":$PATH:" in
    *":$CARGO_BIN:"*) ;;
    *) PATH="$CARGO_BIN:$PATH"; export PATH ;;
esac
hash -r 2>/dev/null || true

MSRV="$(sed -n 's/^[[:space:]]*rust-version[[:space:]]*=[[:space:]]*"\([0-9][0-9.]*\)".*/\1/p' "$ROOT/Cargo.toml" 2>/dev/null | sed -n '1p')"
REQUIRED_RUST="$RUST_FLOOR"
if [ -n "$MSRV" ] && version_ge "$MSRV" "$RUST_FLOOR"; then
    REQUIRED_RUST="$MSRV"
fi

if command -v rustup >/dev/null 2>&1; then
    toolchains="$(rustup toolchain list 2>/dev/null || true)"
    stable_present=0
    if printf '%s\n' "$toolchains" | grep '^stable' >/dev/null 2>&1; then
        stable_present=1
    fi

    if [ "$stable_present" -eq 0 ]; then
        step "Rust stable toolchain is missing"
        if [ "$DRY_RUN" -eq 1 ]; then
            info "would run: rustup toolchain install stable --profile minimal --no-self-update"
            PREREQ_OK=0
        else
            rustup toolchain install stable --profile minimal --no-self-update \
                || rustup toolchain install stable --profile minimal
        fi
    else
        info "rustup stable toolchain is installed"
    fi

    if [ -n "${RUSTUP_TOOLCHAIN:-}" ]; then
        warn "RUSTUP_TOOLCHAIN=$RUSTUP_TOOLCHAIN overrides rust-toolchain.toml; ensure it provides Rust $REQUIRED_RUST or newer"
    fi

    if [ "$DRY_RUN" -eq 0 ] || [ "$stable_present" -eq 1 ]; then
        rustc_version="$(rustup run stable rustc --version 2>/dev/null | awk '{print $2}')" || rustc_version=""
        if [ -z "$rustc_version" ]; then
            if [ "$DRY_RUN" -eq 1 ]; then
                warn "cannot determine the stable rustc version"
                PREREQ_OK=0
            else
                fail "stable rustc is not usable; check 'rustup toolchain list'"
            fi
        elif ! version_ge "$rustc_version" "$REQUIRED_RUST"; then
            if [ "$DRY_RUN" -eq 1 ]; then
                warn "stable rustc $rustc_version is older than required $REQUIRED_RUST"
                PREREQ_OK=0
            else
                fail "stable rustc $rustc_version is older than required $REQUIRED_RUST. Run 'rustup toolchain install stable' (downloads) and re-run; the installer does not call rustup update."
            fi
        else
            step "Using rustc $rustc_version (required $REQUIRED_RUST)"
        fi
    fi
else
    sys_ver=""
    if command -v cargo >/dev/null 2>&1 && command -v rustc >/dev/null 2>&1; then
        sys_ver="$(rustc --version 2>/dev/null | awk '{print $2}')" || sys_ver=""
    fi

    if [ -n "$sys_ver" ] && version_ge "$sys_ver" "$REQUIRED_RUST"; then
        step "Using existing Rust $sys_ver (no rustup; rust-toolchain.toml is ignored)"
    elif [ "${RUSTYBOT_SKIP_RUSTUP:-0}" = "1" ]; then
        fail "Rust $REQUIRED_RUST or newer is required; no adequate toolchain was found and RUSTYBOT_SKIP_RUSTUP=1"
    else
        step "Rust is missing or older than $REQUIRED_RUST; installing rustup"
        if [ "$DRY_RUN" -eq 1 ]; then
            info "would download https://sh.rustup.rs and run it with --profile minimal --default-toolchain stable"
            PREREQ_OK=0
        else
            command -v curl >/dev/null 2>&1 || fail "curl is required to install rustup"
            TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/rustybot-install.XXXXXX")"
            if ! curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs -o "$TMP_DIR/rustup-init.sh"; then
                fail "could not download rustup-init; install Rust manually from https://rustup.rs and re-run"
            fi
            sh "$TMP_DIR/rustup-init.sh" -y --profile minimal --default-toolchain stable --no-modify-path
            if [ -f "${CARGO_HOME:-$HOME/.cargo}/env" ]; then
                . "${CARGO_HOME:-$HOME/.cargo}/env"
            fi
            hash -r 2>/dev/null || true
            command -v cargo >/dev/null 2>&1 || fail "cargo not found after rustup install"
            command -v rustc >/dev/null 2>&1 || fail "rustc not found after rustup install"
            rustc_version="$(cd "$ROOT" && rustc --version | awk '{print $2}')"
            version_ge "$rustc_version" "$REQUIRED_RUST" \
                || fail "rustc $rustc_version is older than required $REQUIRED_RUST"
            step "Using rustc $rustc_version (required $REQUIRED_RUST)"
            info "Add '. \"$HOME/.cargo/env\"' to your shell profile if cargo is not found in new shells."
        fi
    fi
fi

# -------------------------------------------------------------------- Destination

if [ "$FORCE_USER" -eq 1 ]; then
    DEST_ROOT="$HOME/Applications"
elif [ -w /Applications ]; then
    DEST_ROOT="/Applications"
else
    DEST_ROOT="$HOME/Applications"
    info "/Applications is not writable; using $DEST_ROOT"
fi
DEST="$DEST_ROOT/Rustybot.app"
step "Install destination: $DEST"

for other in /Applications/Rustybot.app "$HOME/Applications/Rustybot.app"; do
    [ "$other" = "$DEST" ] && continue
    [ -d "$other" ] && warn "another copy exists at $other; LaunchServices may pick the wrong one"
done

PIDS="$({
    pgrep -u "$(id -u)" -x Rustybot 2>/dev/null || true
    pgrep -u "$(id -u)" -f 'Rustybot.app/Contents/Helpers/rustybot-service' 2>/dev/null || true
} | sort -u | tr '\n' ' ')"
if [ -n "$PIDS" ]; then
    warn "Rustybot appears to be running (pids: $PIDS); quit it, then relaunch the new copy"
fi

if [ "$DRY_RUN" -eq 1 ]; then
    info "would run: bash \"$ROOT/scripts/build-app.sh\""
    info "would install: $ROOT/dist/Rustybot.app -> $DEST"
    info "would verify: Info.plist, executables, AppIcon.icns, codesign --verify --deep --strict"
    info "would not open the app"
    info "no changes made"
    if [ "$PREREQ_OK" -eq 1 ]; then
        exit 0
    fi
    exit 3
fi

# ------------------------------------------------------------------------- Build

step "Building the app"
bash "$ROOT/scripts/build-app.sh"
SRC="$ROOT/dist/Rustybot.app"
[ -d "$SRC" ] || fail "build did not produce $SRC"

# ----------------------------------------------------------------------- Install

is_icns() {
    [ -f "$1" ] && [ -s "$1" ] || return 1
    [ "$(head -c 4 "$1" 2>/dev/null || true)" = "icns" ]
}

verify_app() {
    app="$1"
    plist="$app/Contents/Info.plist"
    [ -d "$app" ] && [ -f "$plist" ] || return 1
    plutil -lint "$plist" >/dev/null 2>&1 || return 1
    bid="$(plutil -extract CFBundleIdentifier raw -o - "$plist" 2>/dev/null)" || return 1
    [ "$bid" = "com.rustybot.app" ] || return 1
    icon_key="$(plutil -extract CFBundleIconFile raw -o - "$plist" 2>/dev/null)" || return 1
    [ "$icon_key" = "AppIcon" ] || return 1
    [ -x "$app/Contents/MacOS/Rustybot" ] || return 1
    [ -x "$app/Contents/Helpers/rustybot-service" ] || return 1
    is_icns "$app/Contents/Resources/AppIcon.icns" || return 1
    codesign --verify --deep --strict "$app" >/dev/null 2>&1 || return 1
    return 0
}

try_install() {
    src="$1"
    root="$2"
    dest="$root/Rustybot.app"
    stage="$root/.Rustybot.app.staging.$$"
    old="$root/.Rustybot.app.old.$$"

    DEST="$dest"
    STAGE_PATH="$stage"
    OLD_PATH=""
    NEW_PLACED=0

    rm -rf "$stage"
    if ! ditto "$src" "$stage"; then
        rm -rf "$stage"
        STAGE_PATH=""
        return 1
    fi
    if ! verify_app "$stage"; then
        rm -rf "$stage"
        STAGE_PATH=""
        return 2
    fi

    if [ -e "$dest" ]; then
        if ! mv "$dest" "$old"; then
            rm -rf "$stage"
            STAGE_PATH=""
            return 1
        fi
        OLD_PATH="$old"
    fi

    if ! mv "$stage" "$dest"; then
        if [ -n "$OLD_PATH" ] && [ -e "$OLD_PATH" ]; then
            mv "$OLD_PATH" "$dest" || true
            OLD_PATH=""
        fi
        rm -rf "$stage"
        STAGE_PATH=""
        return 1
    fi
    STAGE_PATH=""
    NEW_PLACED=1

    if ! verify_app "$dest"; then
        rm -rf "$dest"
        if [ -n "$OLD_PATH" ] && [ -e "$OLD_PATH" ]; then
            mv "$OLD_PATH" "$dest" || true
        fi
        OLD_PATH=""
        NEW_PLACED=0
        return 2
    fi

    NEW_PLACED=0
    if [ -n "$OLD_PATH" ] && [ -e "$OLD_PATH" ]; then
        rm -rf "$OLD_PATH" || warn "could not remove old copy at $OLD_PATH"
        OLD_PATH=""
    fi
    return 0
}

mkdir -p "$DEST_ROOT" || fail "cannot create $DEST_ROOT"
[ -w "$DEST_ROOT" ] || fail "$DEST_ROOT is not writable"

if try_install "$SRC" "$DEST_ROOT"; then
    :
else
    rc=$?
    if [ "$rc" -eq 1 ] && [ "$FORCE_USER" -eq 0 ] && [ "$DEST_ROOT" = "/Applications" ]; then
        warn "/Applications install failed (permissions); falling back to $HOME/Applications"
        DEST_ROOT="$HOME/Applications"
        DEST="$DEST_ROOT/Rustybot.app"
        mkdir -p "$DEST_ROOT" || fail "cannot create $DEST_ROOT"
        try_install "$SRC" "$DEST_ROOT" || fail "install failed; the previous installation was left untouched or restored"
    else
        fail "install failed; the previous installation was left untouched or restored"
    fi
fi

step "Installed $DEST"
info "version $(plutil -extract CFBundleShortVersionString raw -o - "$DEST/Contents/Info.plist" 2>/dev/null || echo unknown)"
info "Launch with: open \"$DEST\""
info "The app is ad-hoc signed; Gatekeeper rejects it for distribution (expected)."
if [ -n "$PIDS" ]; then
    info "Quit the previously running Rustybot before launching the new copy."
fi
