#!/usr/bin/env python3
# 模拟随包 ffmpeg n7.1.1 的限制（tools/ffmpeg/build_ffmpeg_win.sh：--disable-everything，只开 file/pipe 协议，无 lavfi 输入设备，无 color/testsrc 以外的源滤镜）
import os, sys
a = sys.argv[1:]
for i, x in enumerate(a):
    if x == 'lavfi' and i > 0 and a[i-1] == '-f':
        sys.stderr.write('[strict] Unknown input format: lavfi\n'); sys.exit(1)
    if x == '-i' and i + 1 < len(a) and (a[i+1] == '-' or a[i+1].startswith('fd:')):
        sys.stderr.write('[strict] Error opening input: Protocol not found\n'); sys.exit(1)
if a and a[-1] == '-' and not ('-f' in a and 'null' in a):
    sys.stderr.write('[strict] Error opening output -: Protocol not found\n'); sys.exit(1)
os.execv('/usr/bin/ffmpeg', ['/usr/bin/ffmpeg'] + a)
