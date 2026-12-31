"""python audit-perf5.py src/docs/rewrite artifacts perf-negative.json  -- checks temp copies only"""
import json,csv,sys,subprocess,shutil,tempfile
from pathlib import Path
docs,art,out=map(Path,sys.argv[1:])
src=art/'studio-windows'/'artifacts'/'verify'
def read(p):return json.loads(p.read_text(encoding='utf-8-sig'))
def write(p,v):p.write_text(json.dumps(v,ensure_ascii=False,indent=1),encoding='utf-8')
m=read(src/'evidence-manifest.json')
args=[m['commit'],str(m['run_id']),str(m['run_attempt'])]
tests=[]
for name,filename,key,metric in [('normal','play01-diag.json','samples','切换视频'),('one_frame_only','play01-diag.json','samples','切换视频'),('one_query_only','search10k.json','samples_ms','组合查询'),('one_memory_point','perf02-memory.json',None,'压力恢复')]:
 with tempfile.TemporaryDirectory() as td:
  root=Path(td)/'verify';dest=Path(td)/'results'
  shutil.copytree(src,root)
  file=next(root.rglob(filename));v=read(file)
  if name!='normal':
   if key:v[key]=v[key][:1]
   else:v=v[:1]
   write(file,v)
  subprocess.run([sys.executable,'-I','-B','-X','utf8',str(docs/'tools/evidence_manifest.py'),str(root),*args,m['platform'],m['job']],capture_output=True,check=True)
  r=subprocess.run([sys.executable,'-I','-B','-X','utf8',str(docs/'ledger.py'),str(root),str(dest),*args],capture_output=True)
  with (dest/'benchmarks.csv').open(encoding='utf-8-sig')as f:
   rows=[{'metric':s[2],'received':s[12],'judgement':s[19]}for s in list(csv.reader(f))[1:]if s[0]==metric and s[7].startswith('Rust')and s[12]!='NOT_RUN']
  ok=(r.returncode==0 and bool(rows))if name=='normal' else r.returncode!=0 and not any('达标' in x['judgement'] and '未达标' not in x['judgement']for x in rows)
  tests.append(dict(case=name,exit=r.returncode,rows=rows,ok=ok))
  print(name,r.returncode,rows[:1])
write(out,tests)
sys.exit(1 if not all(t['ok']for t in tests)else 0)
