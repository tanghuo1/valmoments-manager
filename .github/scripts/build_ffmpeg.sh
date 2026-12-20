#!/usr/bin/env bash
# 精简版 ffmpeg（Windows x64，静态单文件）：只做「拉伸成 16:9」重编码。
# 解码 h264/hevc，编码用显卡（NVENC / AMF）或 Windows 自带 Media Foundation，音频直接复制。
set -euxo pipefail
FFVER=${FFVER:-n7.1.1}
OUT=${1:-$PWD/ffmpeg-out}
W=$PWD/ffbuild
mkdir -p "$W" "$OUT"
cd "$W"
sudo apt-get update -y
sudo apt-get install -y --no-install-recommends mingw-w64 nasm pkg-config make git
DEPS=$W/deps
mkdir -p "$DEPS/include"
git clone --depth 1 https://github.com/FFmpeg/nv-codec-headers.git
make -C nv-codec-headers install PREFIX="$DEPS"
git clone --depth 1 https://github.com/GPUOpen-LibrariesAndSDKs/AMF.git amf
cp -r amf/amf/public/include "$DEPS/include/AMF"
git clone --depth 1 -b "$FFVER" https://github.com/FFmpeg/FFmpeg.git ffmpeg
cd ffmpeg
export PKG_CONFIG_PATH=$DEPS/lib/pkgconfig
./configure \
  --arch=x86_64 --target-os=mingw32 --cross-prefix=x86_64-w64-mingw32- --pkg-config=pkg-config \
  --enable-static --disable-shared --disable-debug --disable-doc --disable-network --disable-autodetect \
  --disable-everything --enable-w32threads \
  --disable-ffplay --disable-ffprobe --enable-ffmpeg \
  --enable-protocol=file,pipe \
  --enable-demuxer=mov,matroska,h264,hevc \
  --enable-muxer=mp4,mov \
  --enable-decoder=h264,hevc,aac,mp3 \
  --enable-parser=h264,hevc,aac,mpegaudio \
  --enable-bsf=h264_mp4toannexb,hevc_mp4toannexb,aac_adtstoasc,h264_metadata,hevc_metadata \
  --enable-filter=scale,setsar,setdar,format,null,anull,aresample,copy,fps \
  --enable-swscale --enable-swresample \
  --enable-mediafoundation --enable-encoder=h264_mf \
  --enable-ffnvcodec --enable-nvenc --enable-encoder=h264_nvenc \
  --enable-amf --enable-encoder=h264_amf \
  --enable-encoder=aac \
  --extra-cflags="-I$DEPS/include -O2" --extra-ldflags="-static -static-libgcc" --pkg-config-flags=--static
make -j"$(nproc)"
x86_64-w64-mingw32-strip ffmpeg.exe
cp ffmpeg.exe "$OUT/ffmpeg.exe"
cp COPYING.LGPLv2.1 "$OUT/LICENSE-ffmpeg.txt"
./ffmpeg.exe -version 2>/dev/null || true
ls -l "$OUT"
