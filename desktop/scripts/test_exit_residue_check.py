#!/usr/bin/env python3
"""exit_residue_check.py 自测（Linux/macOS）：正常收尾的进程树判通过；退出时留下孤儿、或拒绝关闭需要强杀的判失败。
用法：python3 test_exit_residue_check.py；退出码 0 全部符合预期。"""
import json, os, subprocess, sys, tempfile, textwrap

HERE = os.path.dirname(os.path.abspath(__file__))
TOOL = os.path.join(HERE, 'exit_residue_check.py')

GOOD = textwrap.dedent('''
    import signal, subprocess, sys, time
    kid = subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(120)'])
    def bye(*_):
        kid.terminate(); kid.wait(); sys.exit(0)
    signal.signal(signal.SIGTERM, bye)
    while True: time.sleep(0.2)
''')
ORPHAN = textwrap.dedent('''
    import signal, subprocess, sys, time
    kid = subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(40)'], start_new_session=True)
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(0))   # 退出但不回收子进程
    while True: time.sleep(0.2)
''')
STUBBORN = textwrap.dedent('''
    import signal, time
    signal.signal(signal.SIGTERM, signal.SIG_IGN)          # 不响应关闭请求
    while True: time.sleep(0.2)
''')


def run(src, profile=''):
    d = tempfile.mkdtemp(prefix='vm-exit-')
    script = os.path.join(d, 'app.py')
    open(script, 'w').write(src)
    out = os.path.join(d, 'r.json')
    args = [sys.executable, TOOL, '--out', out, '--run', '1.5', '--grace', '2', '--wait', '1']
    if profile:
        args += ['--profile', profile]
    code = subprocess.run(args + ['--', sys.executable, script], capture_output=True, text=True).returncode
    return code, json.load(open(out))


def main():
    ok = True
    code, r = run(GOOD)
    c1 = code == 0 and r['ok'] and r['tree_seen'] >= 2 and not r['residue']
    print('good_tree_passes', c1, json.dumps(r, ensure_ascii=False)[:300]); ok &= c1
    code, r = run(ORPHAN)
    c2 = code == 1 and not r['ok'] and len(r['residue']) == 1
    print('orphan_detected', c2, json.dumps(r, ensure_ascii=False)[:300]); ok &= c2
    for x in r['residue']:
        try:
            os.kill(x['pid'], 9)
        except OSError:
            pass
    code, r = run(STUBBORN)
    c3 = code == 1 and r['forced'] and not r['ok']
    print('stubborn_forced_fails', c3, json.dumps(r, ensure_ascii=False)[:300]); ok &= c3
    print('running 3 checks:', 'PASS' if ok else 'FAIL')
    return 0 if ok else 1


if __name__ == '__main__':
    sys.exit(main())
