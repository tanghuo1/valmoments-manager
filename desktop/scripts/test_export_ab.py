#!/usr/bin/env python3
"""export_ab.py 自测（需要 ffmpeg）：同参数两条 CPU 命令 → 5 对完整、可判定；输出不等价 → FAIL；不足 5 对 → FAIL；
没有显卡的机器上 nvenc/qsv/amf 列必须是 BLOCKED（试编码失败），不能被当作完成。退出码 0 = 全部符合预期。"""
import json, os, subprocess, sys, tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
TOOL = os.path.join(HERE, 'export_ab.py')


def ff():
    d = os.environ.get('VM_FFMPEG_DIR')
    return os.path.join(d, 'ffmpeg') if d else 'ffmpeg'


def main():
    d = tempfile.mkdtemp(prefix='vm-ab-test-')
    src = os.path.join(d, 'src.mp4')
    subprocess.run([ff(), '-hide_banner', '-loglevel', 'error', '-y', '-f', 'lavfi', '-i', 'testsrc2=s=320x180:r=60:d=2', '-c:v', 'libx264', '-preset', 'ultrafast', src], check=True)
    same = f'{ff()} -hide_banner -loglevel error -y -i {{src}} -c:v {{enc}} -preset veryfast -pix_fmt yuv420p {{out}}'
    other = f'{ff()} -hide_banner -loglevel error -y -i {{src}} -vf scale=256:144 -c:v {{enc}} -preset veryfast {{out}}'
    checks = []

    def run(args):
        out = os.path.join(d, f'r{len(checks)}.json')
        code = subprocess.run([sys.executable, TOOL, '--src', src, '--out', out] + args, capture_output=True, text=True).returncode
        return code, json.load(open(out))

    code, r = run(['--old', same, '--new', same, '--encoders', 'cpu'])
    c = r['columns']['cpu']
    checks.append(('cpu_5_pairs_decidable', code in (0, 1) and c['counted'] and len(c['pairs']) == 5 and all(p['equivalent'] for p in c['pairs'])
                   and [p['order'][0] for p in c['pairs']] == ['old', 'new', 'old', 'new', 'old'], c.get('reason')))
    code, r = run(['--old', same, '--new', other, '--encoders', 'cpu'])
    c = r['columns']['cpu']
    checks.append(('non_equivalent_output_fails', code == 1 and c['status'] == 'FAIL' and not c['counted'], c.get('reason')))
    code, r = run(['--old', same, '--new', same, '--encoders', 'cpu', '--pairs', '3'])
    checks.append(('fewer_than_5_pairs_fails', code == 1 and r['columns']['cpu']['status'] == 'FAIL', r['columns']['cpu'].get('reason')))
    code, r = run(['--old', same, '--new', same, '--encoders', 'nvenc,qsv,amf', '--pairs', '5'])
    gpu = r['columns']
    blocked = all(gpu[k]['status'] == 'BLOCKED' and not gpu[k]['counted'] and gpu[k]['pairs'] == [] for k in gpu)
    # 有显卡的机器上这一条不适用（列会真正执行）：只在三列都试编码失败时判定
    if all(not gpu[k]['probe_ok'] for k in gpu):
        checks.append(('gpu_columns_blocked_without_hardware', code == 2 and blocked, {k: gpu[k]['status'] for k in gpu}))
    else:
        checks.append(('gpu_columns_blocked_without_hardware', True, '本机有可用 GPU 编码器：该条不适用'))
    for n, ok, why in checks:
        print(('PASS' if ok else 'FAIL'), n, why)
    print(f'running {len(checks)} checks:', 'PASS' if all(x[1] for x in checks) else 'FAIL')
    return 0 if all(x[1] for x in checks) else 1


if __name__ == '__main__':
    sys.exit(main())
