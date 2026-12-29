#!/usr/bin/env bash
# Reproducible minimal LGPL-only FFmpeg 8.1 shared build for Ocula.
# Shrinks runtime FFmpeg DLLs from ~125 MB (BtbN full build) to ~15-25 MB
# while removing all GPL/nonfree code and all network libraries/protocols.
#
# Usage:
#   ./scripts/build-ffmpeg-minimal-lgpl.sh [x64|x86|arm64] [output_dir]
set -euo pipefail

ARCH="${1:-x64}"
OUT_DIR="${2:-vendor/ffmpeg-minimal-${ARCH}}"
FFMPEG_VERSION="${FFMPEG_VERSION:-8.1}"
WORK_DIR="$(mktemp -d)"

cleanup() {
    rm -rf "$WORK_DIR"
}
trap cleanup EXIT

case "$ARCH" in
    x64)
        FF_ARCH="x86_64"
        FF_TARGET_OS="win64"
        ;;
    x86)
        FF_ARCH="x86"
        FF_TARGET_OS="win32"
        ;;
    arm64)
        FF_ARCH="aarch64"
        FF_TARGET_OS="win64"
        ;;
    *)
        echo "Unsupported arch: $ARCH (expected x64, x86, or arm64)" >&2
        exit 1
        ;;
esac

SRC_TAR="$WORK_DIR/ffmpeg-${FFMPEG_VERSION}.tar.xz"
SRC_DIR="$WORK_DIR/ffmpeg-${FFMPEG_VERSION}"

echo "Downloading FFmpeg ${FFMPEG_VERSION} source ..."
curl -fsSL "https://ffmpeg.org/releases/ffmpeg-${FFMPEG_VERSION}.tar.xz" -o "$SRC_TAR"
tar -xf "$SRC_TAR" -C "$WORK_DIR"

mkdir -p "$OUT_DIR"
PREFIX="$(cd "$OUT_DIR" && pwd)"

EXTRA_FLAGS=()
if [[ -n "${CROSS_PREFIX:-}" ]]; then
    EXTRA_FLAGS+=(--cross-prefix="$CROSS_PREFIX" --enable-cross-compile)
fi
if [[ "${TOOLCHAIN:-}" == "msvc" ]]; then
    EXTRA_FLAGS+=(--toolchain=msvc)
fi
if [[ "$ARCH" == "arm64" ]]; then
    EXTRA_FLAGS+=(--disable-asm)
fi

cd "$SRC_DIR"
./configure \
    --prefix="$PREFIX" \
    --arch="$FF_ARCH" \
    --target-os="$FF_TARGET_OS" \
    --disable-everything \
    --disable-network \
    --disable-programs \
    --disable-doc \
    --disable-debug \
    --disable-avdevice \
    --disable-avfilter \
    --disable-postproc \
    --disable-static \
    --enable-shared \
    --enable-swscale \
    --enable-swresample \
    --enable-d3d11va \
    --enable-dxva2 \
    --enable-demuxer=mov,matroska,flv,ogg,rm,mxf,mpegps,mpegts,mpegvideo \
    --enable-parser=hevc,av1,vp9,mpegvideo,h264,rv30,rv40 \
    --enable-decoder=hevc,av1,vp9,mpeg2video,h264,flv,vp6f,prores,dnxhd,rv30,rv40,theora \
    --enable-hwaccel=hevc_d3d11va,hevc_d3d11va2,av1_d3d11va,av1_d3d11va2,vp9_d3d11va,vp9_d3d11va2,mpeg2_d3d11va,mpeg2_d3d11va2,h264_d3d11va,h264_d3d11va2 \
    "${EXTRA_FLAGS[@]}"

# Hard LGPL compliance gate: fail immediately if GPL or nonfree leaked in.
if grep -qE 'CONFIG_GPL=yes|CONFIG_NONFREE=yes' ffbuild/config.mak; then
    echo "ERROR: GPL or nonfree configuration detected; aborting." >&2
    exit 1
fi

NPROC="$(nproc 2>/dev/null || echo 2)"
make -j"$NPROC"
make install

# Remove unneeded share/pkgconfig artifacts to keep distribution minimal.
rm -rf "$PREFIX/share" "$PREFIX/lib/pkgconfig"

echo "Built minimal LGPL FFmpeg ${FFMPEG_VERSION} (${ARCH}) -> ${PREFIX}"
ls -lh "$PREFIX/bin"
