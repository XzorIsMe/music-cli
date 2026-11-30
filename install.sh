#!/usr/bin/env sh
# music-cli installer for Linux
# Usage: curl -fsSL https://raw.githubusercontent.com/XzorIsMe/music-cli/main/install.sh | sh

set -eu

OWNER="XzorIsMe"
REPO="music-cli"
BIN_DIR="${HOME}/.local/bin"
BIN_PATH="${BIN_DIR}/music"

ARCH="$(uname -m)"

# Если это Arch Linux (есть pacman) и архитектура x86_64 — ставим .pkg.tar.zst
if command -v pacman >/dev/null 2>&1 && { [ "$ARCH" = "x86_64" ] || [ "$ARCH" = "amd64" ]; }; then
    echo "Arch Linux detected. Fetching latest .pkg.tar.zst..."
    PKG_URL="$(curl -fsSL "https://api.github.com/repos/${OWNER}/${REPO}/releases/latest" \
      | grep -oE 'https://[^"]+\.pkg\.tar\.zst' | head -n1 || true)"

    if [ -n "$PKG_URL" ]; then
        TMP_PKG="/tmp/$(basename "$PKG_URL")"
        echo "Downloading $(basename "$PKG_URL")..."
        curl -fsSL "$PKG_URL" -o "$TMP_PKG"
        echo "Installing package via pacman..."
        sudo pacman -U --noconfirm "$TMP_PKG"
        rm -f "$TMP_PKG"
        echo "Done! Run: music"
        exit 0
    else
        echo "Warning: .pkg.tar.zst not found in latest release, falling back to binary..." >&2
    fi
fi

# Стандартная установка бинарника для остальных Linux
case "$ARCH" in
    x86_64|amd64)
        ASSET="music-linux-x86_64"
        ;;
    aarch64|arm64)
        ASSET="music-linux-aarch64"
        ;;
    *)
        echo "Unsupported architecture: $ARCH" >&2
        echo "Build from source instead: cargo build --release" >&2
        exit 1
        ;;
esac

DOWNLOAD_URL="https://github.com/${OWNER}/${REPO}/releases/latest/download/${ASSET}"

echo "Installing music-cli (${ARCH})..."
mkdir -p "$BIN_DIR"

TMP_FILE="${BIN_PATH}.tmp"
if command -v curl >/dev/null 2>&1; then
    curl -fsSL "$DOWNLOAD_URL" -o "$TMP_FILE"
elif command -v wget >/dev/null 2>&1; then
    wget -qO "$TMP_FILE" "$DOWNLOAD_URL"
else
    echo "Error: curl or wget is required." >&2
    exit 1
fi

chmod +x "$TMP_FILE"
mv -f "$TMP_FILE" "$BIN_PATH"

echo ""
echo "Done! music-cli installed to: ${BIN_PATH}"

case ":${PATH}:" in
    *":${BIN_DIR}:"*)
        echo "Run: music"
        ;;
    *)
        echo ""
        echo "Add ${BIN_DIR} to your PATH (for bash/zsh):"
        echo "  export PATH=\"\$HOME/.local/bin:\$PATH\""
        echo "Then run: music"
        ;;
esac
