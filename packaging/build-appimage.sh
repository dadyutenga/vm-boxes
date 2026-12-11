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

QEMU_BIN="$([[ -x /usr/bin/qemu-system-x86_64 ]] && echo /usr/bin/qemu-system-x86_64 || command -v qemu-system-x86_64 || true)"
QEMU_IMG_BIN="$([[ -x /usr/bin/qemu-img ]] && echo /usr/bin/qemu-img || command -v qemu-img || true)"
if [[ -z "$QEMU_BIN" || -z "$QEMU_IMG_BIN" ]]; then
    echo "ERROR: qemu-system-x86_64 and qemu-img must be installed on the build host to bundle QEMU." >&2
    exit 1
fi

echo "==> Building release binary (vm-studio v${VERSION})..."
cargo build --release

echo "==> Assembling AppDir at $APPDIR..."
rm -rf "$APPDIR"
mkdir -p \
    "$APPDIR/usr/bin" \
    "$APPDIR/usr/libexec" \
    "$APPDIR/usr/lib/qemu-bundle" \
    "$APPDIR/usr/lib/qemu-modules" \
    "$APPDIR/usr/share/qemu/ovmf" \
    "$APPDIR/usr/share/applications" \
    "$APPDIR/usr/share/icons/hicolor/scalable/apps" \
    "$APPDIR/usr/share/icons/hicolor/256x256/apps" \
    "$OUT_DIR" \
    "$TOOLS_DIR"

cp "$ROOT_DIR/target/release/vm-studio" "$APPDIR/usr/bin/vm-studio"
chmod +x "$APPDIR/usr/bin/vm-studio"

echo "==> Bundling QEMU runtime (${QEMU_BIN}, ${QEMU_IMG_BIN})..."
cp -L "$QEMU_BIN" "$APPDIR/usr/libexec/qemu-system-x86_64"
cp -L "$QEMU_IMG_BIN" "$APPDIR/usr/libexec/qemu-img"
chmod +x "$APPDIR/usr/libexec/qemu-system-x86_64" "$APPDIR/usr/libexec/qemu-img"

# Bundle core x86_64 QEMU loadable modules (display, audio, USB, UEFI vars)
QEMU_MOD_SRC=""
for cand in /usr/lib64/qemu /usr/lib/x86_64-linux-gnu/qemu /usr/lib/qemu; do
    if [[ -d "$cand" ]]; then
        QEMU_MOD_SRC="$cand"
        break
    fi
done
if [[ -n "$QEMU_MOD_SRC" ]]; then
    for mod in \
        ui-gtk.so ui-sdl.so ui-curses.so ui-opengl.so ui-egl-headless.so \
        hw-display-virtio-vga.so hw-display-virtio-vga-gl.so \
        hw-display-virtio-gpu.so hw-display-virtio-gpu-gl.so \
        hw-display-virtio-gpu-pci.so hw-display-virtio-gpu-pci-gl.so \
        hw-display-qxl.so hw-usb-host.so hw-uefi-vars.so \
        audio-pa.so audio-pipewire.so audio-alsa.so audio-sdl.so; do
        if [[ -f "$QEMU_MOD_SRC/$mod" ]]; then
            cp -L "$QEMU_MOD_SRC/$mod" "$APPDIR/usr/lib/qemu-modules/$mod"
        fi
    done
fi

# Bundle QEMU firmware, SeaBIOS, SeaVGABIOS, iPXE EFI/PXE ROMs, and keymaps (dereferencing symlinks)
for fw_dir in /usr/share/qemu /usr/share/seabios /usr/share/seavgabios /usr/share/ipxe/qemu; do
    if [[ -d "$fw_dir" ]]; then
        cp -rL "$fw_dir"/. "$APPDIR/usr/share/qemu/" 2>/dev/null || true
    fi
done

# Bundle UEFI OVMF firmware pair
for pair in \
    "/usr/share/edk2/ovmf/OVMF_CODE.fd:/usr/share/edk2/ovmf/OVMF_VARS.fd" \
    "/usr/share/OVMF/OVMF_CODE_4M.fd:/usr/share/OVMF/OVMF_VARS_4M.fd" \
    "/usr/share/OVMF/OVMF_CODE.fd:/usr/share/OVMF/OVMF_VARS.fd"; do
    CODE="${pair%%:*}"
    VARS="${pair##*:}"
    if [[ -f "$CODE" && -f "$VARS" ]]; then
        cp -L "$CODE" "$APPDIR/usr/share/qemu/ovmf/OVMF_CODE.fd"
        cp -L "$VARS" "$APPDIR/usr/share/qemu/ovmf/OVMF_VARS.fd"
        break
    fi
done

# Collect shared library dependencies for bundled QEMU binaries & modules,
# excluding core host libc/GPU/display/audio system libraries for cross-distro portability.
should_exclude_lib() {
    local base="$1"
    case "$base" in
        linux-vdso*|ld-linux*|libc.so*|libm.so*|libdl.so*|librt.so*|libpthread.so*|\
        libresolv.so*|libnss_*|libnsl.so*|libutil.so*|libcrypt.so*|\
        libgcc_s.so*|libstdc++.so*|libgomp.so*|\
        libGL.so*|libGLX.so*|libGLdispatch.so*|libEGL.so*|libGLESv2.so*|libOpenGL.so*|\
        libvulkan.so*|libdrm.so*|libdrm_*|libgbm.so*|\
        libwayland-*|libX11*|libxcb*|libXext.so*|libXrender.so*|libXfixes.so*|\
        libXi.so*|libXrandr.so*|libXcursor.so*|libXinerama.so*|libXcomposite.so*|\
        libXdamage.so*|libXau.so*|libXdmcp.so*|libxkbcommon*|libICE.so*|libSM.so*|\
        libasound.so*|libpulse*.so*|libpipewire-*.so*|libjack.so*|\
        libfontconfig.so*|libfreetype.so*|libexpat.so*|libz.so*|\
        libdbus-1.so*|libsystemd.so*|libudev.so*|libcap.so*|libmount.so*|libblkid.so*|\
        libselinux.so*|libpcre2-*.so*|libffi.so*|libglib-2.0.so*|libgobject-2.0.so*|\
        libgio-2.0.so*|libgmodule-2.0.so*|libgthread-2.0.so*|\
        libgtk-3.so*|libgdk-3.so*|libgdk_pixbuf-2.0.so*|libpango*.so*|libcairo*.so*|\
        libatk*.so*|libharfbuzz.so*|libfribidi.so*|libepoxy.so*)
            return 0
            ;;
        *)
            return 1
            ;;
    esac
}

echo "==> Collecting QEMU shared libraries..."
bundle_deps_for() {
    local target="$1"
    ldd "$target" 2>/dev/null | awk '/=> \// { print $3 }' | while read -r lib; do
        [[ -f "$lib" ]] || continue
        local base
        base="$(basename "$lib")"
        if should_exclude_lib "$base"; then
            continue
        fi
        if [[ ! -f "$APPDIR/usr/lib/qemu-bundle/$base" ]]; then
            cp -L "$lib" "$APPDIR/usr/lib/qemu-bundle/$base"
        fi
    done
}

bundle_deps_for "$APPDIR/usr/libexec/qemu-system-x86_64"
bundle_deps_for "$APPDIR/usr/libexec/qemu-img"
for mod in "$APPDIR/usr/lib/qemu-modules"/*.so; do
    [[ -f "$mod" ]] && bundle_deps_for "$mod"
done
# One more transitive pass over bundled libs
for lib in "$APPDIR/usr/lib/qemu-bundle"/*.so*; do
    [[ -f "$lib" ]] && bundle_deps_for "$lib"
done

# Wrapper scripts isolate LD_LIBRARY_PATH strictly to the bundled QEMU binaries
cat > "$APPDIR/usr/bin/qemu-system-x86_64" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
HERE="$(dirname "$(dirname "$(dirname "$(readlink -f "${0}")")")")"
export LD_LIBRARY_PATH="${HERE}/usr/lib/qemu-bundle${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
export QEMU_MODULE_DIR="${HERE}/usr/lib/qemu-modules"
exec "${HERE}/usr/libexec/qemu-system-x86_64" -L "${HERE}/usr/share/qemu" "$@"
EOF
chmod +x "$APPDIR/usr/bin/qemu-system-x86_64"

cat > "$APPDIR/usr/bin/qemu-img" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
HERE="$(dirname "$(dirname "$(dirname "$(readlink -f "${0}")")")")"
export LD_LIBRARY_PATH="${HERE}/usr/lib/qemu-bundle${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
export QEMU_MODULE_DIR="${HERE}/usr/lib/qemu-modules"
exec "${HERE}/usr/libexec/qemu-img" "$@"
EOF
chmod +x "$APPDIR/usr/bin/qemu-img"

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
export APPDIR="${HERE}"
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

echo "==> Packaging standalone AppImage (with bundled QEMU + OVMF)..."
APPIMAGE_EXTRACT_AND_RUN=1 ARCH="$ARCH" "$APPIMAGETOOL" --no-appstream "$APPDIR" "$OUT_APPIMAGE"
chmod +x "$OUT_APPIMAGE"
cp -f "$OUT_APPIMAGE" "$OUT_LATEST"

echo "==> Built AppImage:"
ls -lh "$OUT_APPIMAGE" "$OUT_LATEST"
