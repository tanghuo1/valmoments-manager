"""最小化挂起实验的交替对照汇总（第六轮 D）：读取 perf-ab0-<i>.json（关闭）与 perf-ab1-<i>.json（开启），
按对比较前台、最小化、还原三段的私有工作集与 CPU，输出逐对差值与中位数。只汇总，不改判定。

用法：python ab_summary.py <目录> <输出.json>
"""
import json
import statistics
import sys
from pathlib import Path

d, out = Path(sys.argv[1]), Path(sys.argv[2])
keys = ['idle_ws_private_avg_mib', 'bg_ws_private_avg_mib', 'restore_ws_private_avg_mib', 'idle_cpu_pct', 'bg_cpu_pct']
pairs = []
for i in range(1, 100):
    a, b = d / f'perf-ab0-{i}.json', d / f'perf-ab1-{i}.json'
    if not (a.exists() and b.exists()):
        break
    A, B = (json.loads(x.read_text(encoding='utf-8-sig')) for x in (a, b))
    pairs.append({'pair': i, 'off': {k: A.get(k) for k in keys}, 'on': {k: B.get(k) for k in keys},
                  'diff': {k: (B.get(k) - A.get(k)) if isinstance(A.get(k), (int, float)) and isinstance(B.get(k), (int, float)) else None for k in keys},
                  'bg_parts_off': (A.get('breakdown_mib') or {}).get('minimized'), 'bg_parts_on': (B.get('breakdown_mib') or {}).get('minimized'),
                  'residue_off': A.get('exit_residue'), 'residue_on': B.get('exit_residue')})
med = {k: {'off': statistics.median([p['off'][k] for p in pairs if p['off'][k] is not None]) if pairs else None,
           'on': statistics.median([p['on'][k] for p in pairs if p['on'][k] is not None]) if pairs else None,
           'diff': statistics.median([p['diff'][k] for p in pairs if p['diff'][k] is not None]) if pairs else None} for k in keys}
res = {'pairs': len(pairs), 'median': med, 'detail': pairs,
       'note': '同一安装包、同一虚拟机交替运行；关闭=VM_HIDDEN_SUSPEND=0；空库；只说明最小化挂起这一项的影响'}
out.write_text(json.dumps(res, ensure_ascii=False, indent=1), encoding='utf-8')
print(json.dumps(med, ensure_ascii=False))
