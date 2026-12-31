"""Run: python -B w6-bench.py vmtest.exe result.json [docs/rewrite] [artifacts]. Never change the original evidence."""
import csv,json,sys,tempfile,subprocess,shutil
from pathlib import Path
exe,out=map(lambda x:Path(x).resolve(),sys.argv[1:3])
docs=Path(sys.argv[3] if len(sys.argv)>3 else 'src/docs/rewrite').resolve()
art=Path(sys.argv[4] if len(sys.argv)>4 else 'artifacts').resolve()
src=art/'studio-windows/artifacts/verify'
sys.dont_write_bytecode=True
sys.path.insert(0,str(docs/'tools'))
import bench_protocol as BP
def rd(p):return json.loads(p.read_text(encoding='utf-8-sig'))
def wr(p,v):p.write_text(json.dumps(v,indent=1,ensure_ascii=False),encoding='utf8')
def py(*args):return subprocess.run([sys.executable,'-I','-B','-X','utf8',*args],capture_output=True,timeout=90)
manifest=rd(src/'evidence-manifest.json')
ver=[str(manifest[k])for k in ['commit','run_id','run_attempt']]
result=[]
for case in ['control','one_clip_300','all_cancel_round1','recovery_512_mib','first_frame_8','query_five_fakes','play_summary_p95']:
 with tempfile.TemporaryDirectory()as tmp:
  root=Path(tmp)/'verify'; dest=Path(tmp)/'ledger'; analysis=Path(tmp)/'analyzed'
  shutil.copytree(src,root)
  fp=next(root.rglob('play01-diag.json'));fm=next(root.rglob('perf02-memory.json'))
  play,mem=rd(fp),rd(fm)
  p=play['perf02'];marks={x['name']:x['t'] for x in p['marks']}
  metric='压力恢复'
  if case=='one_clip_300':
   for row in p['switches']:
    for field in ('clip_id','opened','expect','got'):row[field]=p['switches'][0][field]
   wr(fp,play)
  elif case=='all_cancel_round1':
   for row in p['cancels']:row['round']=1
   wr(fp,play)
  elif case=='recovery_512_mib':
   for row in mem:
    if marks['round2_recovery_start']<=row['t']<=marks['round2_recovery_end']:row['ws']=512*1048576
   wr(fm,mem)
  elif case=='first_frame_8':
   metric='切换视频'
   for row in play['samples']:row['code']['frame']=row['expect_frame']=8
   wr(fp,play)
  elif case=='query_five_fakes':
   metric='组合查询'
   f=next(root.rglob('search10k.json'));q=rd(f);q['query_sequence']=['dummy'+str(i%5) for i in range(50)];wr(f,q)
  elif case=='play_summary_p95':
   metric='切换视频'
   f=fp.parent/'summary.json';s=rd(f);next(c for c in s['cases']if c['id']=='PLAY-01.diag')['metrics']['p95_ms']=4999.0;wr(f,s)
  problems=BP.check_play(play)[0]+BP.check_perf02(play,mem)[0]
  if case=='query_five_fakes':problems+=BP.check_search(q)[0]
  rc=None;fail=[]
  if case not in ('query_five_fakes','play_summary_p95'):
   r=subprocess.run([str(exe),'analyze-bench',str(fp),str(fm),str(analysis),'0','4'],capture_output=True,timeout=45)
   rc=r.returncode
   fail=[x['id']for x in rd(analysis/'bench-cases.json')['cases']if x['status']!='PASS']
  py(docs/'tools/evidence_manifest.py',root,*ver,manifest['platform'],manifest['job']).check_returncode()
  r=py(docs/'ledger.py',root,dest,*ver)
  with (dest/'benchmarks.csv').open(encoding='utf-8-sig',newline='')as f:
   rows=[x[2:3]+x[12:18]+x[19:20] for x in list(csv.reader(f))[1:] if x[0]==metric and x[7].startswith('Rust')]
  good=any('达标'in x[-1]and'未达标'not in x[-1]for x in rows)
  ok=(rc==0 and not fail and not problems and r.returncode==0 and good) if case=='control' else ((rc is None or rc!=0)and r.returncode!=0 and not good)
  result.append(dict(case=case,rust_rc=rc,rust_failed=fail,python_problems=problems[:3],ledger_rc=r.returncode,rows=rows,as_expected=ok))
  print(case,rc,fail,r.returncode,good,ok,flush=True)
wr(out,result)
sys.exit(int(not all(t['as_expected'] for t in result)))
