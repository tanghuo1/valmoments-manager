#!/usr/bin/env bash
# ValMoments Studio 随包媒体工具：Windows x64 静态 ffmpeg.exe + ffprobe.exe（Linux 上用 mingw 交叉编译）。
# 只开启导出管线与测试需要的能力：trim/atrim/setpts/asetpts/scale/setsar/pad/crop/fps/format/aformat/
# aresample/anullsrc/apad/concat/tpad/select/testsrc2；解码 h264/hevc/aac/mp3/vp9/av1(dav1d 未启用→仅 h264/hevc 为主)；
# 编码 NVENC / AMF / Media Foundation / libx264（软件备选）+ AAC；封面 mjpeg；测试用 rawvideo/pcm。
# 旧版 v0.18 精简 ffmpeg 没有 ffprobe 和滤镜，不能复用（计划 03 §3.1）。
set -euxo pipefail
FFVER=${FFVER:-n7.1.1}
X264REF=${X264REF:-stable}
OUT=${1:-$PWD/ffmpeg-out}
W=$PWD/ffbuild
mkdir -p "$W" "$OUT"
cd "$W"
sudo apt-get update -y
sudo apt-get install -y --no-install-recommends mingw-w64 nasm pkg-config make git
DEPS=$W/deps
mkdir -p "$DEPS/include" "$DEPS/lib/pkgconfig"
export PKG_CONFIG_PATH=$DEPS/lib/pkgconfig PKG_CONFIG_LIBDIR=$DEPS/lib/pkgconfig
git clone --depth 1 https://github.com/FFmpeg/nv-codec-headers.git
make -C nv-codec-headers install PREFIX="$DEPS"
git clone --depth 1 https://github.com/GPUOpen-LibrariesAndSDKs/AMF.git amf
cp -r amf/amf/public/include "$DEPS/include/AMF"
git clone --depth 1 -b "$X264REF" https://code.videolan.org/videolan/x264.git
( cd x264 && ./configure --host=x86_64-w64-mingw32 --cross-prefix=x86_64-w64-mingw32- --prefix="$DEPS" \
    --enable-static --disable-cli --disable-opencl --bit-depth=8 --chroma-format=420 && make -j"$(nproc)" && make install )
git clone --depth 1 -b "$FFVER" https://github.com/FFmpeg/FFmpeg.git ffmpeg
cd ffmpeg
./configure \
  --arch=x86_64 --target-os=mingw32 --cross-prefix=x86_64-w64-mingw32- --pkg-config=pkg-config \
  --enable-static --disable-shared --disable-debug --disable-doc --disable-network --disable-autodetect \
  --disable-everything --enable-w32threads --enable-gpl \
  --disable-ffplay --enable-ffprobe --enable-ffmpeg \
  --enable-protocol=file,pipe \
  --enable-demuxer=mov,matroska,webm_dash_manifest,h264,hevc,aac,mp3,wav,rawvideo,flv,avi \
  --enable-muxer=mp4,mov,null,wav,rawvideo,pcm_s16le,image2,mjpeg \
  --enable-decoder=h264,hevc,mpeg4,vp9,aac,mp3,opus,pcm_s16le,pcm_f32le,rawvideo,mjpeg \
  --enable-encoder=aac,mjpeg,rawvideo,pcm_s16le,libx264,wrapped_avframe \
  --enable-parser=h264,hevc,aac,mpegaudio,vp9,opus,mjpeg \
  --enable-bsf=h264_mp4toannexb,hevc_mp4toannexb,aac_adtstoasc,h264_metadata,hevc_metadata \
  --enable-filter=trim,atrim,setpts,asetpts,scale,setsar,setdar,pad,crop,fps,format,aformat,aresample,anullsrc,apad,concat,tpad,select,aselect,null,anull,copy,testsrc2,transpose,hflip,vflip,rotate \
  --enable-swscale --enable-swresample \
  --enable-libx264 \
  --enable-mediafoundation --enable-encoder=h264_mf \
  --enable-ffnvcodec --enable-nvenc --enable-encoder=h264_nvenc \
  --enable-amf --enable-encoder=h264_amf \
  --extra-cflags="-I$DEPS/include -O2" --extra-ldflags="-L$DEPS/lib -static -static-libgcc" --pkg-config-flags=--static
make -j"$(nproc)"
x86_64-w64-mingw32-strip ffmpeg.exe ffprobe.exe
cp ffmpeg.exe ffprobe.exe "$OUT/"
{
  echo "FFmpeg $FFVER（GPL，含 libx264）静态构建，供 ValMoments Studio 调用。源码：https://github.com/FFmpeg/FFmpeg/tree/$FFVER"
  echo "配置：$(grep -m1 'FFMPEG_CONFIGURATION' config.h | cut -d'"' -f2)"
  echo; cat COPYING.GPLv2
} > "$OUT/LICENSE-ffmpeg.txt"
ls -l "$OUT"
