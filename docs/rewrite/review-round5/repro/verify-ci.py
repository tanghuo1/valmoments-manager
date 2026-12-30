"""python verify-ci.py artifacts recalc output.json. Read CI artifacts and the regenerated ledger."""
from pathlib import Path
import csv,sys,json,hashlib,math,re,statistics
art,rec,out=map(Path,sys.argv[1:4]);w=art/'studio-windows'
sha='7fd065c51c9d045452326410c74aee6439dc1bc2'
def read(p):return json.loads(p.read_text(encoding='utf-8-sig'))
def rows(p):
 with p.open(encoding='utf-8-sig',newline='') as f:return [[x.replace(chr(92),'/') for x in r] for r in csv.reader(f)]
r={}
digests=set()
for p in art.rglob('evidence-manifest.json'):
 d=read(p)
 assert d['commit']==sha and str(d['run_id'])=='52709372375' and str(d['run_attempt'])=='1'
 for e in d['files']:
  f=(p.parent/e['path']).resolve()
  assert f.is_relative_to(p.parent.resolve()) and f not in digests
  assert f.stat().st_size==e['bytes'] and hashlib.sha256(f.read_bytes()).hexdigest()==e['sha256'],f
  digests.add(f)
r['verified_files']=len(digests)
r['manifests']=len(list(art.rglob('evidence-manifest.json')))
r['setup_sha256']=hashlib.sha256(next(w.rglob('*setup.exe')).read_bytes()).hexdigest()
assert r['setup_sha256']=='4b025639b799ee037d4a23ee07df4494e0d466baa822eed4abf9dc9043331e56'
for k in ['acceptance.csv','benchmarks.csv']:
 a,b=rows(art/'ledger'/k),rows(rec/k)
 r[k]=dict(n=len(a)-1,normalized_diff=sum(x!=y for x,y in zip(a,b)))
 assert a==b, (k,[(i,j,x[:45],y[:45])for i,(u,v)in enumerate(zip(a,b))for j,(x,y)in enumerate(zip(u,v)) if x!=y][:2])
r['perf_rows_with_values']=sum(x[12] not in ('NOT_RUN','未知','') for x in b[1:])
r['perf_rows_with_results']=sum(x[19]!='NOT_RUN'for x in b[1:])
r['queries']={}
q=read(next(w.rglob('search10k.json')))
for stat in [q['n1000'],q]:
 vals=sorted(stat['samples_ms'])
 assert len(vals)==50 and vals[24]==stat['p50_ms'] and vals[47]==stat['p95_ms']
 r['queries'][str(stat['n'])]={'n_samples':len(vals),'p50_ms':vals[24],'p95_ms':vals[47]}
r['reported_recovery_counts']=[x[12] for x in b[1:] if x[0]=='压力恢复' and x[7].startswith('Rust')]
d=read(next(w.rglob('bench-play.json')));s=d['samples']
assert d['config']==dict(clips=10,rounds=5) and d['found_clips']==10
assert len(s)==d['measured']==d['correct']==50 and d['timeouts']==0
assert all(x['expect']==Path(x['clip']).stem[-1]==x['code']['id'] and x['code']['frame']==0 and x['correct'] and 0<x['ms']<5000 for x in s)
ids={x['clip_id']:x['expect'] for x in s}
assert len(ids)==10 and len(set(ids.values()))==10
for i in range(5):
 a=[x for x in s if x['round']==i]
 assert len(a)==10 and {x['clip_id']:x['expect']for x in a}==ids
t=sorted(x['ms'] for x in s)
assert t[24]==d['p50_ms'] and t[47]==d['p95_ms']
r['play']=dict(n=50,p50_ms=t[24],p95_ms=t[47],max_ms=t[-1])
p=d['perf02'];assert not p['errors']
for i in (1,2,3):
 a=[x for x in p['switches'] if x['round']==i];c=[x for x in p['cancels'] if x['round']==i]
 assert len(a)==100 and len(set(x['i'] for x in a))==100
 assert all(x['ok'] and x['opened']==x['clip_id'] and ids[x['clip_id']]==x['expect']==x['got'] and 0<x['ms']<5000 for x in a)
 assert len(c)==5 and len(set(x['job_id'] for x in c))==5 and all(x['started'] and not x['error'] and x['terminal']=='cancelled'for x in c)
assert len({x['job_id'] for x in p['cancels']})==15
r.update(switches=300,cancels=15)
mem=read(next(w.rglob('perf02-memory.json')))
marks={x['name']:x['t'] for x in p['marks']}
r['windows']={}
last=0
assert len(marks)==len(p['marks'])
for label in ['baseline','round1','round1_recovery','round2','round2_recovery','round3','round3_recovery']:
 start,end=marks[label+'_start'],marks[label+'_end']
 assert last<=start<end and ('recovery' not in label or start-last>=59000)
 last=end
for label in ['baseline','round1','round1_recovery','round2','round2_recovery','round3','round3_recovery']:
 start,end=marks[label+'_start'],marks[label+'_end']
 a=[x for x in mem if start<=x['t']<=end]
 assert a and all(x['ws']>0 and x['cpu_seconds']>=0 for x in a)
 gaps=[y['t']-x['t'] for x,y in zip(a,a[1:])]
 assert a[0]['t']-start<=2500 and end-a[-1]['t']<=2500 and max(gaps)<=2500
 if label=='baseline' or 'recovery' in label:assert len(a)>=50 and end-start>=59000 and a[-1]['t']-a[0]['t']>=55000
 r['windows'][label]=dict(samples=len(a),span_ms=a[-1]['t']-a[0]['t'],max_gap_ms=max(gaps),mean=round(statistics.mean(x['ws'] for x in a)/1048576,1),peak=round(max(x['ws'] for x in a)/1048576,1))
m=read(next(w.rglob('media-cases.json')))
r['media']={k:m[k]for k in ('passed','failed','blocked')}
times=m['environment']['export_timings']
r['exports']={}
for prefix in ['单片拉伸 a','单片拉伸 b','手动','击杀速剪']:
 a=[x['millis'] for x in times if x['name'].startswith(prefix)]
 assert len(a)==5
 r['exports'][prefix]=dict(n=len(a),median=statistics.median(a) if a else None,ms=a)
r['rust_linux_pass']=sum(int(n)for n in re.findall(r' (\d+) passed;',next((art/'linux-test-results').rglob('cargo-test.log')).read_text(encoding='utf-8-sig')))
out.write_text(json.dumps(r,indent=2,ensure_ascii=False),encoding='utf-8')
print({k:v for k,v in r.items() if k not in ('setup_sha256','windows','exports')})
print(r['exports'])
