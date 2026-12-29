"""python audit-gate.py path/to/docs/rewrite/ledger.py [report.json]"""
from pathlib import Path
import tempfile, sys, json, csv, importlib.util
spec=importlib.util.spec_from_file_location("reviewed_ledger",Path(sys.argv[1]).resolve())
m=importlib.util.module_from_spec(spec)
spec.loader.exec_module(m)
res=[]
def assess(case,actual,ok):
 res.append(dict(case=case,actual=actual,status='PASS' if ok else 'FAIL'))
def dump(p,obj):
 p.parent.mkdir(exist_ok=True,parents=True)
 p.write_text(json.dumps(obj,ensure_ascii=False),encoding='utf-8')
with tempfile.TemporaryDirectory() as td:
 root=Path(td)/'input'
 out=Path(td)/'out'
 out.mkdir()
 commit='1'*40
 case=dict(id='R1.example',status='PASS',actual='fixture')
 for key,fields in [('no_commit',{'dirty':False}),('no_dirty',{'commit':commit}),('other_commit',{'commit':'2'*40,'dirty':False})]:
  dump(root/key/'summary.json',dict(cases=[case],**fields))
 c,used,ignored=m.load_summaries(str(root),commit)
 for key in ('no_commit','no_dirty','other_commit'):
  accepted=any(key in x for x in used)
  assess(key,{'accepted':accepted},not accepted)
 dump(root/'other_commit'/'media-cases.json',{'environment':{'export_timings':[dict(name='单片拉伸 a fixture',millis=987654)]}})
 c={'PLAY-01.diag':dict(actual='收到 49/50，缺 1 次',status='FAIL',run='simulation')}
 m.bench(c,str(root),commit,'sample',str(out))
 with (out/'benchmarks.csv').open(encoding='utf-8-sig') as f: rows=list(csv.DictReader(f))
 stale=[r['中位数或汇总值'] for r in rows if '987654' in r['中位数或汇总值']]
 assess('filtered_commit_media_timings',stale,not stale)
 rr=next(r for r in rows if r['场景']=='切换视频' and 'H.264' in r['样本'] and r['版本'].startswith('Rust'))
 assess('49_of_50',{k:rr[k] for k in ['实测总次数','失败次数','中位数或汇总值','判定']},rr['实测总次数']!='50' and rr['失败次数']!='0')
print(json.dumps(res,ensure_ascii=False))
if len(sys.argv)>2:dump(Path(sys.argv[2]),res)
sys.exit(int(any(r['status']=='FAIL' for r in res)))
