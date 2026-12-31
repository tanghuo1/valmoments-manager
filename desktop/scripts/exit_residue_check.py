#!/usr/bin/env python3
"""第七轮 D：退出 10 秒后无残留进程检查（跨平台，标准库，不进安装包）。

启动被测程序 → 运行 N 秒并记下它的整棵进程树（含创建时间，避免 PID 复用误判）→ 请求正常关闭
（Windows：taskkill 不带 /F，即发 WM_CLOSE；其他系统：SIGTERM）→ 最多等 6 秒，仍未退出则强制结束并记为 forced
→ 再等 10 秒 → 检查：记下的进程（PID + 创建时间相同）是否还活着；命令行含资料目录的进程是否存在。
退出码：0 无残留且正常退出；1 有残留或需要强制结束；2 参数或环境问题。

用法：python3 exit_residue_check.py --out r.json [--profile DIR] [--run 12] [--wait 10] -- <程序> [参数...]
Windows CI 的同类检查在 verify.ps1（UI.exit_no_residue、PERF-03.exit_residue_ci）与 perf-sample.ps1；本脚本便于在隔离机上单独复跑。
"""
import argparse, json, os, signal, subprocess, sys, time

WIN = os.name == 'nt'


def snapshot():
    """返回 {pid: (ppid, start, cmdline)}"""
    out = {}
    if WIN:
        ps = ('Get-CimInstance Win32_Process | ForEach-Object { "{0}`t{1}`t{2}`t{3}" -f $_.ProcessId, $_.ParentProcessId, '
              '$_.CreationDate.ToFileTimeUtc(), ($_.CommandLine -replace "`t"," ") }')
        r = subprocess.run(['powershell', '-NoProfile', '-Command', ps], capture_output=True, text=True, encoding='utf-8', errors='replace')
        for line in r.stdout.splitlines():
            p = line.split('\t')
            if len(p) >= 3 and p[0].isdigit():
                out[int(p[0])] = (int(p[1]), p[2], p[3] if len(p) > 3 else '')
        return out
    for d in os.listdir('/proc'):
        if not d.isdigit():
            continue
        try:
            with open(f'/proc/{d}/stat', 'rb') as f:
                st = f.read().decode('utf-8', 'replace')
            rest = st[st.rfind(')') + 2:].split()
            with open(f'/proc/{d}/cmdline', 'rb') as f:
                cmd = f.read().replace(b'\0', b' ').decode('utf-8', 'replace').strip()
            if rest[0] == 'Z':
                continue  # 僵尸已经退出，只差父进程回收
            out[int(d)] = (int(rest[1]), rest[19], cmd)
        except (OSError, IndexError):
            pass
    return out


def tree(root, snap):
    keep = {root} if root in snap else set()
    changed = True
    while changed:
        changed = False
        for pid, (ppid, _, _) in snap.items():
            if ppid in keep and pid not in keep:
                keep.add(pid)
                changed = True
    return {pid: snap[pid] for pid in keep}


def request_close(pid):
    if WIN:
        subprocess.run(['taskkill', '/PID', str(pid)], capture_output=True)
    else:
        os.kill(pid, signal.SIGTERM)


def main(argv=None):
    ap = argparse.ArgumentParser()
    ap.add_argument('--out', required=True)
    ap.add_argument('--profile', default='')
    ap.add_argument('--run', type=float, default=12.0, help='关闭前运行的秒数')
    ap.add_argument('--grace', type=float, default=6.0, help='请求关闭后等待正常退出的秒数')
    ap.add_argument('--wait', type=float, default=10.0, help='退出后再等多少秒检查残留')
    ap.add_argument('cmd', nargs=argparse.REMAINDER)
    a = ap.parse_args(argv)
    cmd = a.cmd[1:] if a.cmd and a.cmd[0] == '--' else a.cmd
    if not cmd:
        print('缺少被测程序', file=sys.stderr)
        return 2
    env = dict(os.environ)
    if a.profile:
        env['VM_PROFILE_DIR'] = a.profile
    p = subprocess.Popen(cmd, env=env)
    t0 = time.time()
    seen = {}
    while time.time() - t0 < a.run and p.poll() is None:
        seen.update(tree(p.pid, snapshot()))
        time.sleep(0.5)
    alive_before = p.poll() is None
    forced = False
    if alive_before:
        request_close(p.pid)
        try:
            p.wait(timeout=a.grace)
        except subprocess.TimeoutExpired:
            forced = True
            p.kill()
            p.wait()
    time.sleep(a.wait)
    now = snapshot()
    left = [{'pid': pid, 'cmd': info[2][:200]} for pid, info in seen.items() if pid != p.pid and pid in now and now[pid][1] == info[1]]
    by_profile = [{'pid': pid, 'cmd': c[:200]} for pid, (_, _, c) in now.items() if a.profile and a.profile in c and pid != os.getpid()]
    res = {'cmd': cmd, 'ran_sec': round(time.time() - t0, 1), 'alive_before_close': alive_before, 'exit_code': p.returncode, 'forced': forced,
           'tree_seen': len(seen), 'residue': left, 'residue_by_profile': by_profile, 'wait_sec': a.wait,
           'ok': alive_before and not forced and not left and not by_profile}
    with open(a.out, 'w', encoding='utf-8') as f:
        json.dump(res, f, ensure_ascii=False, indent=2)
    print(json.dumps({k: res[k] for k in ('ok', 'forced', 'tree_seen', 'residue')}, ensure_ascii=False))
    return 0 if res['ok'] else 1


if __name__ == '__main__':
    sys.exit(main())
