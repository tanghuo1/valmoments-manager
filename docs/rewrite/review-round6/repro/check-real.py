"""python check-real.py artifacts verified.json real.json. Run after verify-ci.py. No writes to artifacts."""
import sys,json,csv,statistics,hashlib
from pathlib import Path
art,check,dest=map(Path,sys.argv[1:4])
def rd(p):return json.loads(p.read_text(encoding='utf-8-sig'))
def sha(p):return hashlib.sha256(p.read_bytes()).hexdigest()
s=rd(check);root=art/'studio-windows';data=rd(next(root.rglob('play01-diag.json')))
q=rd(next(root.rglob('search10k.json')))
assert rd(next(root.rglob('bench-play.json')))==data
assert all(x.get('expect_frame',0)==0 and x['code']['frame']==0 for x in data['samples'])
seq=['三杀 芮娜|new','芮娜 三杀|old','ace|kills','space|long','4K|big','五杀 日落之城|new','收藏|old','待剪|kills','捷风 胜|long','森寒|big']
assert q['query_sequence']==seq*5
perf=data['perf02']; rr=[]
for i in range(1,4):
 a=sorted((x for x in perf['switches'] if x['round']==i),key=lambda x:x['i'])
 assert [x['i']for x in a]==list(range(100))
 assert ''.join(x['expect']for x in a)=='defghijklm'*10
 assert len(set(x['clip_id'] for x in a))==10
 rr.append(dict(round=i,clips=10,switched=len(a),cancelled=sum(x['round']==i for x in perf['cancels']),recovery_mib=s['windows']['round%d_recovery'%i]['mean']))
summary=next(rd(p) for p in root.rglob('summary.json')if rd(p)['suite']=='Bench')
metrics=next(x['metrics']for x in summary['cases'] if x['id']=='PLAY-01.diag')
assert metrics['p95_ms']==s['play']['p95_ms']
a=art/'compare';ab=rd(a/'ab-summary.json')
pairs=[]
for i in range(1,6):
 p={}
 for mode,k in enumerate(['off','on']):
  d=rd(a/'ab'/('perf-ab%d-%d.json'%(mode,i)))
  assert d['residue_after_10s']==0
  for field,m in [('samples','idle_ws_private_avg_mib'),('bg_samples','bg_ws_private_avg_mib')]:
   points=d[field]
   assert [v['t'] for v in points]==list(range(31))
   assert abs(statistics.mean(v['ws_private'] for v in points)/2**20-d[m])<0.051
  p[k]={m:d[m]for m in ab['median']}
  p[k]['first_below_30_mib_s']=next((v['t'] for v in d['bg_samples'] if v['ws_private']/2**20<30),None)
 pairs.append(p)
for m,v in ab['median'].items():
 for k in ['off','on']:assert statistics.median(x[k][m]for x in pairs)==v[k]
 assert abs(statistics.median(x['on'][m]-x['off'][m]for x in pairs)-v['diff'])<1e-6
out=dict(switches=rr,play_p95_confirmed=metrics['p95_ms'],first_frame_zero=50,query_sequence=seq,query_repeats=5,ab_raw_means_checked=20,ab_pairs=pairs,ab_medians=ab['median'],setup_bytes=next(root.rglob('*setup.exe')).stat().st_size)
dest.write_text(json.dumps(out,ensure_ascii=False,indent=1),encoding='utf8')
print('ok',rr,ab['median']['bg_ws_private_avg_mib'])
