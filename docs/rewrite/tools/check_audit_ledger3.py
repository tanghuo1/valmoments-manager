#!/usr/bin/env python3
"""把第三轮审核脚本 audit_ledger3.py 的四组场景写成断言（T4）：
complete → 三个依赖项保持原判（全部 PASS），退出 0；
missing_media / damaged_media → 三项都不能 PASS，生成器退出非零；
wrong_attempt → 三项都不能 PASS。错误放行时本脚本退出 1。
用法：python3 check_audit_ledger3.py <audit_ledger3 输出.json> [结果.json]"""
import json
import sys

data = {r['scenario']: r for r in json.load(open(sys.argv[1], encoding='utf-8'))}
res = []


def chk(name, ok, actual):
    res.append({'case': name, 'status': 'PASS' if ok else 'FAIL', 'actual': actual})


ids = ('VM-27', 'MED-03', 'MED-05')
c = data.get('complete', {})
chk('complete_keeps_pass', c.get('code') == 0 and all((c.get('acceptance') or {}).get(i) == 'PASS' for i in ids), c.get('acceptance'))
for sc in ('missing_media', 'damaged_media'):
    r = data.get(sc, {})
    acc = r.get('acceptance') or {}
    chk(sc + '_not_pass', len(acc) == 3 and all(acc.get(i) != 'PASS' for i in ids) and r.get('code') not in (0, None), {'acc': acc, 'code': r.get('code')})
r = data.get('wrong_attempt', {})
acc = r.get('acceptance') or {}
chk('wrong_attempt_not_pass', len(acc) == 3 and all(acc.get(i) != 'PASS' for i in ids), acc)
for x in res:
    print(f"[{x['status']}] AUDIT_LEDGER3.{x['case']}: {json.dumps(x['actual'], ensure_ascii=False)}")
if len(sys.argv) > 2:
    json.dump(res, open(sys.argv[2], 'w', encoding='utf-8'), ensure_ascii=False, indent=1)
sys.exit(1 if any(x['status'] != 'PASS' for x in res) else 0)
