#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
VERSION="${VERSION:-0.1.0}"

if ! command -v dpkg >/dev/null 2>&1; then
    echo "error: dpkg is required to determine the Debian package architecture." >&2
    echo "fix: run this script on Debian/Ubuntu/WSL, or install dpkg." >&2
    exit 1
fi

ARCH="${ARCH:-$(dpkg --print-architecture)}"
PKG_NAME="mydb"
if [ -z "${STAGING_ROOT:-}" ]; then
    STAGING_ROOT="$(mktemp -d "${TMPDIR:-/tmp}/mydb-deb.XXXXXXXXXX")"
    CLEAN_STAGING_ROOT=1
else
    CLEAN_STAGING_ROOT=0
fi
PKG_DIR="$STAGING_ROOT/${PKG_NAME}_${VERSION}_${ARCH}"
OUT_DIR="$ROOT_DIR/dist"

cleanup() {
    if [ "$CLEAN_STAGING_ROOT" -eq 1 ]; then
        rm -rf "$STAGING_ROOT"
    fi
}
trap cleanup EXIT

cd "$ROOT_DIR"

if ! command -v cargo >/dev/null 2>&1; then
    echo "error: cargo is required. Install a current Rust toolchain with rustup." >&2
    exit 1
fi

if ! command -v cc >/dev/null 2>&1; then
    echo "error: a C compiler named 'cc' is required by native Rust dependencies." >&2
    echo "fix: on Debian/Ubuntu/WSL run: sudo apt update && sudo apt install -y build-essential cmake" >&2
    exit 1
fi

if ! command -v c++ >/dev/null 2>&1; then
    echo "error: a C++ compiler named 'c++' is required by native Rust dependencies." >&2
    echo "fix: on Debian/Ubuntu/WSL run: sudo apt update && sudo apt install -y build-essential cmake" >&2
    exit 1
fi

if ! command -v cmake >/dev/null 2>&1; then
    echo "error: cmake is required by native Rust dependencies." >&2
    echo "fix: on Debian/Ubuntu/WSL run: sudo apt update && sudo apt install -y build-essential cmake" >&2
    exit 1
fi

if ! command -v dpkg-deb >/dev/null 2>&1; then
    echo "error: dpkg-deb is required to build the .deb package." >&2
    echo "fix: on Debian/Ubuntu/WSL run: sudo apt update && sudo apt install -y dpkg-dev" >&2
    exit 1
fi

CARGO_VERSION="$(cargo --version | awk '{print $2}')"
CARGO_MAJOR="${CARGO_VERSION%%.*}"
CARGO_REST="${CARGO_VERSION#*.}"
CARGO_MINOR="${CARGO_REST%%.*}"

if [ "$CARGO_MAJOR" -lt 1 ] || { [ "$CARGO_MAJOR" -eq 1 ] && [ "$CARGO_MINOR" -lt 85 ]; }; then
    echo "error: cargo 1.85 or newer is required for Rust 2024 edition and resolver = \"3\"." >&2
    echo "found: cargo $CARGO_VERSION" >&2
    echo "fix: install/update Rust with rustup, then ensure \$HOME/.cargo/bin is first in PATH." >&2
    exit 1
fi

cargo build --release -p db-node

mkdir -p "$PKG_DIR/DEBIAN"
mkdir -p "$PKG_DIR/usr/bin"
mkdir -p "$PKG_DIR/etc/mydb"
mkdir -p "$PKG_DIR/var/lib/mydb"
mkdir -p "$PKG_DIR/var/log/mydb"
mkdir -p "$PKG_DIR/lib/systemd/system"
mkdir -p "$OUT_DIR"

install -m 0755 "$ROOT_DIR/target/release/db-node" "$PKG_DIR/usr/bin/mydb"
install -m 0644 "$ROOT_DIR/packaging/debian/mydb.env" "$PKG_DIR/etc/mydb/mydb.env"
install -m 0644 "$ROOT_DIR/packaging/debian/mydb.service" "$PKG_DIR/lib/systemd/system/mydb.service"
install -m 0644 "$ROOT_DIR/packaging/debian/conffiles" "$PKG_DIR/DEBIAN/conffiles"
install -m 0755 "$ROOT_DIR/packaging/debian/postinst" "$PKG_DIR/DEBIAN/postinst"
install -m 0755 "$ROOT_DIR/packaging/debian/prerm" "$PKG_DIR/DEBIAN/prerm"
install -m 0755 "$ROOT_DIR/packaging/debian/postrm" "$PKG_DIR/DEBIAN/postrm"

sed \
    -e "s/@VERSION@/${VERSION}/g" \
    -e "s/@ARCH@/${ARCH}/g" \
    "$ROOT_DIR/packaging/debian/control" > "$PKG_DIR/DEBIAN/control"

dpkg-deb --build "$PKG_DIR" "$OUT_DIR/${PKG_NAME}_${VERSION}_${ARCH}.deb"

echo "Built $OUT_DIR/${PKG_NAME}_${VERSION}_${ARCH}.deb"
echo "Install with: cd $OUT_DIR && sudo apt install ./${PKG_NAME}_${VERSION}_${ARCH}.deb"
