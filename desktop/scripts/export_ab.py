#!/usr/bin/env python3
"""第七轮 C：编码器分列 + 新旧版同机交替对照工具（标准库 + 同目录 ffmpeg/ffprobe，不进安装包）。

每个编码器列（cpu=libx264、nvenc=h264_nvenc、qsv=h264_qsv、amf=h264_amf）：
  1. 试编码（1 帧）——只证明编码器存在，**不算完成**；
  2. 同机、同源、同参数交替执行 old/new 至少 5 对（ABAB…，每对先后顺序轮换），每次写到 /tmp 下的新文件，
     进程结束后再探测输出（编码中不探测），核对等价输出：帧数、宽高、像素比、时长差 ≤ 1 帧；
  3. 判定：5 对全部成功且等价 → 计算 new/old 耗时比的中位数，≤ 1.05 通过；否则判失败或 BLOCKED（写明原因）。

old/new 命令是模板，占位符：{src} 源文件、{out} 输出文件、{enc} ffmpeg 编码器名。例如：
  --new "vmtest-export {src} {out} {enc}"  --old "python legacy_export.py {src} {out} {enc}"
（新版可用 VM_TEST_ENCODER=<编码器> vmtest media 走应用同一套导出；旧版用旧版发布构建的导出入口。两者必须在同一台机器、同一份源上运行。）
用法：python3 export_ab.py --src a.mp4 --old "<模板>" --new "<模板>" --pairs 5 --encoders cpu,nvenc,qsv,amf --out ab.json
退出码：0 所有请求的列都完成并通过；1 有列失败；2 有列 BLOCKED（编码器不可用或命令缺失）。
"""
import argparse, json, os, shlex, shutil, statistics, subprocess, sys, tempfile, time

ENC = {'cpu': 'libx264', 'nvenc': 'h264_nvenc', 'qsv': 'h264_qsv', 'amf': 'h264_amf'}


def tool(name):
    d = os.environ.get('VM_FFMPEG_DIR')
    if d:
        p = os.path.join(d, name + ('.exe' if os.name == 'nt' else ''))
        if os.path.exists(p):
            return p
    return shutil.which(name)


def try_encode(ffmpeg, enc):
    # 随包 ffmpeg 不含 lavfi 输入与 color 源（只开 file/pipe 协议），试编码改用 rawvideo 管道输入的一帧灰图
    frame = bytes([128]) * (256 * 144 * 3 // 2)
    r = subprocess.run([ffmpeg, '-hide_banner', '-loglevel', 'error', '-f', 'rawvideo', '-pix_fmt', 'yuv420p', '-s', '256x144', '-r', '30',
                        '-i', 'pipe:0', '-frames:v', '1', '-c:v', enc, '-f', 'null', '-'], input=frame, capture_output=True)
    return r.returncode == 0, (r.stderr or b'').decode('utf-8', 'replace').strip()[-300:]


def probe(ffprobe, f):
    r = subprocess.run([ffprobe, '-v', 'error', '-count_packets', '-select_streams', 'v:0', '-show_entries',
                        'stream=width,height,sample_aspect_ratio,nb_read_packets,avg_frame_rate:format=duration', '-of', 'json', f],
                       capture_output=True, text=True)
    if r.returncode != 0:
        return None
    j = json.loads(r.stdout)
    s = (j.get('streams') or [{}])[0]
    num, den = (s.get('avg_frame_rate') or '0/1').split('/')
    return {'w': s.get('width'), 'h': s.get('height'), 'sar': s.get('sample_aspect_ratio', '1:1'), 'frames': int(s.get('nb_read_packets') or 0),
            'fps': float(num) / float(den or 1), 'dur': float(j.get('format', {}).get('duration') or 0)}


def run_once(tpl, src, enc, tmpdir, tag):
    out = os.path.join(tmpdir, f'{tag}-{time.time_ns()}.mp4')  # 先写 /tmp，结束后才探测
    cmd = [a.format(src=src, out=out, enc=enc) for a in shlex.split(tpl)]
    t = time.perf_counter()
    r = subprocess.run(cmd, capture_output=True, text=True)
    ms = (time.perf_counter() - t) * 1000
    return {'ok': r.returncode == 0 and os.path.exists(out), 'ms': round(ms, 1), 'out': out, 'code': r.returncode, 'err': (r.stderr or '')[-300:]}


def equivalent(a, b):
    if not a or not b:
        return False
    tol = 1.0 / max(a['fps'], 1)
    return a['w'] == b['w'] and a['h'] == b['h'] and a['sar'] == b['sar'] and abs(a['frames'] - b['frames']) <= 1 and abs(a['dur'] - b['dur']) <= tol + 1e-6


def column(name, args, ffmpeg, ffprobe, tmpdir):
    enc = ENC[name]
    ok, err = try_encode(ffmpeg, enc)
    col = {'encoder': enc, 'probe_ok': ok, 'probe_error': None if ok else err, 'pairs': []}
    if not ok:
        col.update(status='BLOCKED', reason=f'编码器 {enc} 在本机不可用（试编码失败）：需要对应显卡与驱动', counted=False)
        return col
    for i in range(args.pairs):
        order = ('old', 'new') if i % 2 == 0 else ('new', 'old')
        runs = {}
        for side in order:
            runs[side] = run_once(getattr(args, side), args.src, enc, tmpdir, f'{name}-{side}-{i}')
        po, pn = (probe(ffprobe, runs[s]['out']) if runs[s]['ok'] else None for s in ('old', 'new'))
        eq = equivalent(po, pn)
        col['pairs'].append({'pair': i + 1, 'order': order, 'old_ms': runs['old']['ms'], 'new_ms': runs['new']['ms'], 'old_ok': runs['old']['ok'], 'new_ok': runs['new']['ok'],
                             'equivalent': eq, 'old_probe': po, 'new_probe': pn, 'ratio': round(runs['new']['ms'] / runs['old']['ms'], 4) if runs['old']['ms'] else None,
                             'errors': {s: runs[s]['err'] for s in runs if not runs[s]['ok']}})
        for s in runs:
            try:
                os.remove(runs[s]['out'])
            except OSError:
                pass
    good = [p for p in col['pairs'] if p['old_ok'] and p['new_ok'] and p['equivalent']]
    if len(good) < args.pairs or args.pairs < 5:
        col.update(status='FAIL', reason=f'完整等价的对数 {len(good)}/{args.pairs}（至少 5 对、全部成功且输出等价才能判定）', counted=False)
        return col
    med = statistics.median(p['ratio'] for p in good)
    col.update(status='PASS' if med <= args.limit else 'FAIL', median_ratio=round(med, 4), limit=args.limit, counted=True,
               reason=f'5 对交替，new/old 耗时比中位数 {med:.3f}（门槛 {args.limit}）')
    return col


def main(argv=None):
    ap = argparse.ArgumentParser()
    ap.add_argument('--src', required=True)
    ap.add_argument('--old', required=True)
    ap.add_argument('--new', required=True)
    ap.add_argument('--pairs', type=int, default=5)
    ap.add_argument('--limit', type=float, default=1.05)
    ap.add_argument('--encoders', default='cpu,nvenc,qsv,amf')
    ap.add_argument('--out', required=True)
    a = ap.parse_args(argv)
    ffmpeg, ffprobe = tool('ffmpeg'), tool('ffprobe')
    if not ffmpeg or not ffprobe:
        print('缺少 ffmpeg/ffprobe（设 VM_FFMPEG_DIR 或放到 PATH）', file=sys.stderr)
        return 2
    tmpdir = tempfile.mkdtemp(prefix='vm-ab-')
    res = {'tool': 'export_ab.py', 'src': a.src, 'pairs': a.pairs, 'machine': {'os': os.name, 'cpu_count': os.cpu_count()}, 'columns': {}}
    for name in [x.strip() for x in a.encoders.split(',') if x.strip()]:
        res['columns'][name] = column(name, a, ffmpeg, ffprobe, tmpdir)
        print(name, res['columns'][name]['status'], res['columns'][name].get('reason'))
    shutil.rmtree(tmpdir, ignore_errors=True)
    st = [c['status'] for c in res['columns'].values()]
    res['overall'] = 'FAIL' if 'FAIL' in st else 'BLOCKED' if 'BLOCKED' in st else 'PASS'
    with open(a.out, 'w', encoding='utf-8') as f:
        json.dump(res, f, ensure_ascii=False, indent=2)
    return {'PASS': 0, 'FAIL': 1, 'BLOCKED': 2}[res['overall']]


if __name__ == '__main__':
    sys.exit(main())
