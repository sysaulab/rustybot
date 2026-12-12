#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd -P)"
cd "$ROOT"

command -v xcrun >/dev/null 2>&1 || {
    echo "error: xcrun not found; install Command Line Tools (xcode-select --install)" >&2
    exit 1
}
SDKROOT="$(xcrun --sdk macosx --show-sdk-path 2>/dev/null)" || {
    echo "error: cannot locate the macOS SDK; check xcode-select -p" >&2
    exit 1
}
export SDKROOT
export MACOSX_DEPLOYMENT_TARGET=14.0

# Static ONNX Runtime (CoreML) references the Clang availability runtime. CLT
# does not link it by default in release builds, so add it explicitly. Derive
# the runtime from the active toolchain so CLT and full Xcode both work.
clang_rt_dir() {
    clang_bin="$(xcrun --find clang 2>/dev/null || true)"
    if [ -n "$clang_bin" ]; then
        clang_lib="$(dirname "$clang_bin")/../lib/clang"
    else
        clang_lib="/Library/Developer/CommandLineTools/usr/lib/clang"
    fi
    [ -d "$clang_lib" ] || return 0
    runtime="$(find "$clang_lib" -name 'libclang_rt.osx.a' 2>/dev/null | sed -n '1p')"
    [ -n "$runtime" ] && dirname "$runtime"
}

CLANG_RT_DIR="$(clang_rt_dir || true)"
if [ -n "$CLANG_RT_DIR" ]; then
    if [ -n "${CARGO_ENCODED_RUSTFLAGS:-}" ]; then
        export CARGO_ENCODED_RUSTFLAGS="${CARGO_ENCODED_RUSTFLAGS}"$'\x1f'"-L$CLANG_RT_DIR"$'\x1f'"-lclang_rt.osx"
    elif [ -n "${RUSTFLAGS:-}" ]; then
        case "$CLANG_RT_DIR" in
            *[[:space:]]*)
                echo "warning: clang runtime path contains spaces; set CARGO_ENCODED_RUSTFLAGS manually" >&2
                ;;
            *)
                export RUSTFLAGS="$RUSTFLAGS -L $CLANG_RT_DIR -lclang_rt.osx"
                ;;
        esac
    else
        export CARGO_ENCODED_RUSTFLAGS="-L$CLANG_RT_DIR"$'\x1f'"-lclang_rt.osx"
    fi
fi

echo "==> Building rustybot-service (release)"
cargo build --release -p rustybot-service

echo "==> Building Rustybot (SwiftPM)"
swift build -c release --package-path apps/macos
BIN_DIR="$(swift build -c release --package-path apps/macos --show-bin-path)"

is_icns() {
    [ -f "$1" ] && [ -s "$1" ] || return 1
    [ "$(head -c 4 "$1" 2>/dev/null || true)" = "icns" ]
}

# Prefer a user-supplied icon, then the tracked proper icon, then the old
# generated fallback; only generate if no source exists.
ICON_SRC=""
for candidate in build/icon.icns assets/icon.icns apps/macos/Resources/AppIcon.icns; do
    if [ -e "$candidate" ]; then
        if is_icns "$candidate"; then
            ICON_SRC="$candidate"
            break
        fi
        echo "warning: ignoring invalid icon: $candidate" >&2
    fi
done

if [ -z "$ICON_SRC" ]; then
    echo "==> Generating fallback icon"
    mkdir -p build/icon.iconset
    swift scripts/make-icon.swift build/icon-1024.png
    while read -r size name; do
        sips -z "$size" "$size" build/icon-1024.png --out "build/icon.iconset/icon_${name}.png" >/dev/null
    done <<'SPECS'
16 16x16
32 16x16@2x
32 32x32
64 32x32@2x
128 128x128
256 128x128@2x
256 256x256
512 256x256@2x
512 512x512
1024 512x512@2x
SPECS
    iconutil -c icns build/icon.iconset -o build/generated-icon.icns
    ICON_SRC=build/generated-icon.icns
fi

echo "==> Using icon $ICON_SRC"
is_icns "$ICON_SRC" || {
    echo "error: $ICON_SRC is not a valid .icns" >&2
    exit 1
}

APP="$ROOT/dist/Rustybot.app"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Helpers" "$APP/Contents/Resources"
cp apps/macos/Resources/Info.plist "$APP/Contents/Info.plist"
cp "$BIN_DIR/Rustybot" "$APP/Contents/MacOS/Rustybot"
cp target/release/rustybot-service "$APP/Contents/Helpers/rustybot-service"
cp "$ICON_SRC" "$APP/Contents/Resources/AppIcon.icns"
is_icns "$APP/Contents/Resources/AppIcon.icns" || {
    echo "error: bundled AppIcon.icns is invalid" >&2
    exit 1
}

TRAY_SRC=""
for candidate in assets/tinyicon.svg assets/trayicon.svg; do
    if [ -f "$candidate" ]; then
        TRAY_SRC="$candidate"
        break
    fi
done
if [ -n "$TRAY_SRC" ]; then
    echo "==> Using tray icon $TRAY_SRC"
    cp "$TRAY_SRC" "$APP/Contents/Resources/trayicon.svg"
fi

for lproj in apps/macos/Resources/*.lproj; do
    if [ -d "$lproj" ]; then
        cp -R "$lproj" "$APP/Contents/Resources/"
        if [ -f "$lproj/Localizable.strings" ]; then
            plutil -lint "$lproj/Localizable.strings" >/dev/null
        fi
    fi
done

chmod +x "$APP/Contents/MacOS/Rustybot" "$APP/Contents/Helpers/rustybot-service"

plutil -lint "$APP/Contents/Info.plist"
echo "==> Linking check"
otool -L "$APP/Contents/Helpers/rustybot-service"

echo "==> Ad-hoc signing"
codesign --force --sign - --timestamp=none "$APP/Contents/Helpers/rustybot-service"
codesign --force --sign - --timestamp=none "$APP"
codesign --verify --deep --strict "$APP"

echo "Built $APP"
echo "Open it with: open \"$APP\""
