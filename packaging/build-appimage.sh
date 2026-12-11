#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

ARCH="${ARCH:-x86_64}"
APP_NAME="VM-Studio"
VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n1)"
OUT_DIR="$ROOT_DIR/dist"
APPDIR="$ROOT_DIR/target/AppDir"
TOOLS_DIR="$ROOT_DIR/target/tools"
APPIMAGETOOL="$TOOLS_DIR/appimagetool-${ARCH}.AppImage"
OUT_APPIMAGE="$OUT_DIR/${APP_NAME}-${VERSION}-${ARCH}.AppImage"
OUT_LATEST="$OUT_DIR/${APP_NAME}-${ARCH}.AppImage"

echo "==> Building release binary (vm-studio v${VERSION})..."
cargo build --release

echo "==> Assembling AppDir at $APPDIR..."
rm -rf "$APPDIR"
mkdir -p \
    "$APPDIR/usr/bin" \
    "$APPDIR/usr/share/applications" \
    "$APPDIR/usr/share/icons/hicolor/scalable/apps" \
    "$APPDIR/usr/share/icons/hicolor/256x256/apps" \
    "$OUT_DIR" \
    "$TOOLS_DIR"

cp "$ROOT_DIR/target/release/vm-studio" "$APPDIR/usr/bin/vm-studio"
chmod +x "$APPDIR/usr/bin/vm-studio"

cp "$ROOT_DIR/packaging/vm-studio.desktop" "$APPDIR/vm-studio.desktop"
cp "$ROOT_DIR/packaging/vm-studio.desktop" "$APPDIR/usr/share/applications/vm-studio.desktop"

cp "$ROOT_DIR/packaging/vm-studio.svg" "$APPDIR/usr/share/icons/hicolor/scalable/apps/vm-studio.svg"
if [[ ! -f "$ROOT_DIR/packaging/vm-studio.png" ]] && command -v rsvg-convert >/dev/null 2>&1; then
    rsvg-convert -w 256 -h 256 "$ROOT_DIR/packaging/vm-studio.svg" -o "$ROOT_DIR/packaging/vm-studio.png"
fi
cp "$ROOT_DIR/packaging/vm-studio.png" "$APPDIR/vm-studio.png"
cp "$ROOT_DIR/packaging/vm-studio.png" "$APPDIR/usr/share/icons/hicolor/256x256/apps/vm-studio.png"

cat > "$APPDIR/AppRun" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
HERE="$(dirname "$(readlink -f "${0}")")"
export PATH="${HERE}/usr/bin:${PATH}"
export VM_STUDIO_APPIMAGE=1
exec "${HERE}/usr/bin/vm-studio" "$@"
EOF
chmod +x "$APPDIR/AppRun"

if [[ ! -x "$APPIMAGETOOL" ]]; then
    echo "==> Downloading appimagetool (${ARCH})..."
    curl -fsSL \
        "https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-${ARCH}.AppImage" \
        -o "$APPIMAGETOOL"
    chmod +x "$APPIMAGETOOL"
fi

echo "==> Packaging AppImage..."
APPIMAGE_EXTRACT_AND_RUN=1 ARCH="$ARCH" "$APPIMAGETOOL" --no-appstream "$APPDIR" "$OUT_APPIMAGE"
chmod +x "$OUT_APPIMAGE"
cp -f "$OUT_APPIMAGE" "$OUT_LATEST"

echo "==> Built AppImage:"
ls -lh "$OUT_APPIMAGE" "$OUT_LATEST"
