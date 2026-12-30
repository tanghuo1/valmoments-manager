"""Run: python audit-paths4.py src/docs/rewrite artifacts attachment-binding.json. Temp copies only."""
from pathlib import Path
import tempfile,shutil,json,csv,subprocess,sys
docs,art,out=map(Path,sys.argv[1:4])
SOURCE=art/'studio-windows'/'artifacts'/'verify'
def read(f):return json.loads(f.read_text(encoding='utf-8-sig'))
m=read(SOURCE/'evidence-manifest.json')
args=[m['commit'],str(m['run_id']),str(m['run_attempt'])]
results=[]
for scene in ('complete','missing_before_manifest','other_subdir','prefix_sibling','empty_json'):
 with tempfile.TemporaryDirectory() as temp:
  root=Path(temp)/'copy';dest=Path(temp)/'ledger'
  shutil.copytree(SOURCE,root)
  f=next(root.rglob('media-cases.json'));suite=f.parent
  if scene!='complete':f.unlink()
  if scene in ('other_subdir','prefix_sibling','empty_json'):
   q={'other_subdir':suite/'archived','prefix_sibling':suite.with_name(suite.name+'-previous'),'empty_json':suite}[scene]
   q.mkdir(exist_ok=True)
   (q/f.name).write_text('{"cases":[],"environment":{}}',encoding='utf-8')
  subprocess.run([sys.executable,'-I','-X','utf8','-B',str(docs/'tools/evidence_manifest.py'),str(root),*args,m['platform'],m['job']],capture_output=True,check=True)
  run=subprocess.run([sys.executable,'-I','-X','utf8','-B',str(docs/'ledger.py'),str(root),str(dest),*args],capture_output=True)
  if not (dest/'acceptance.csv').exists():raise RuntimeError(run.stderr.decode('utf-8','replace')[-360:])
  with (dest/'acceptance.csv').open(encoding='utf-8-sig')as stream:
   res={row[0]:row[5]for row in csv.reader(stream)if row[0]in('VM-27','MED-03','MED-05')}
  ok=len(res)==3 and (all(s=='PASS'for s in res.values()) and run.returncode==0 if scene=='complete' else all(s!='PASS'for s in res.values()) and run.returncode!=0)
  results.append(dict(scenario=scene,statuses=res,exitcode=run.returncode,ok=ok))
  print(scene,run.returncode,res,ok)
out.write_text(json.dumps(results,indent=2),encoding='utf-8')
sys.exit(int(not all(x['ok'] for x in results)))
