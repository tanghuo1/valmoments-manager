#!/usr/bin/env python3
"""给一个证据目录生成 evidence-manifest.json：绑定完整提交号、CI 运行号、重试次数、平台、作业与每个文件的 SHA-256。

用法：python3 docs/rewrite/tools/evidence_manifest.py <证据目录> <完整提交号> <运行号> <重试次数> <平台> <作业名>
台账（ledger.py）只读取清单里列出、且校验值一致的文件；不在任何清单里的结果一律不采信。
"""
import hashlib
import json
import os
import sys


def sha256(p):
    h = hashlib.sha256()
    with open(p, 'rb') as f:
        for b in iter(lambda: f.read(1 << 20), b''):
            h.update(b)
    return h.hexdigest()


def main():
    try:
        sys.stdout.reconfigure(encoding='utf-8')
    except Exception:  # noqa: BLE001
        pass
    root, commit, run_id, attempt, platform, job = sys.argv[1:7]
    if len(commit) != 40:
        sys.exit('提交号必须是完整的 40 位')
    files = []
    for d, _, names in os.walk(root):
        for n in sorted(names):
            if n == 'evidence-manifest.json':
                continue
            p = os.path.join(d, n)
            rel = os.path.relpath(p, root).replace(os.sep, '/')
            item = {'path': rel, 'sha256': sha256(p), 'bytes': os.path.getsize(p)}
            if n == 'summary.json':
                try:
                    s = json.load(open(p, encoding='utf-8-sig'))
                    item.update({'suite': s.get('suite'), 'commit': s.get('commit'), 'dirty': s.get('dirty'), 'inject': s.get('inject') or None,
                                 'synthetic': bool(s.get('synthetic'))})
                except Exception as e:  # noqa: BLE001
                    item['error'] = str(e)
            files.append(item)
    files.sort(key=lambda x: x['path'])
    m = {'schema': 1, 'commit': commit, 'run_id': str(run_id), 'run_attempt': str(attempt), 'platform': platform, 'job': job, 'files': files}
    with open(os.path.join(root, 'evidence-manifest.json'), 'w', encoding='utf-8') as f:
        json.dump(m, f, ensure_ascii=False, indent=1)
    print(f'{len(files)} 个文件写入清单（{job} / {platform} / run {run_id}#{attempt} / {commit[:8]}）')


if __name__ == '__main__':
    main()
