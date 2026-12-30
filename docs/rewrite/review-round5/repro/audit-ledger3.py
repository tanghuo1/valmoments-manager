"""Run with python audit-ledger3.py path/to/ledger.py artifacts output.json . All changes affect temporary copies only."""
import csv,json,sys,subprocess,tempfile,shutil
from pathlib import Path
script,art,out=map(Path,sys.argv[1:4])
def read(p):return json.loads(p.read_text(encoding='utf-8-sig'))
src=art/'studio-windows'/'artifacts'/'verify'
manifest=read(src/'evidence-manifest.json')
report=[]
with tempfile.TemporaryDirectory() as td:
 root=Path(td)/'copy'
 shutil.copytree(src,root)
 media=next(root.rglob('media-cases.json'))
 raw=media.read_bytes()
 for scenario in ['complete','missing_media','damaged_media','wrong_attempt']:
  if scenario=='missing_media':media.unlink()
  else:media.write_bytes(raw if scenario!='damaged_media' else raw+b' ')
  dest=Path(td)/scenario
  p=subprocess.run([sys.executable,'-I','-X','utf8','-B',str(script),str(root),str(dest),manifest['commit'],str(manifest['run_id']),str(manifest['run_attempt']) if scenario!='wrong_attempt' else '77'],capture_output=True)
  if not (dest/'ledger.json').exists():
   report.append(dict(scenario=scenario,code=p.returncode,error=p.stderr.decode('utf-8','replace')[:120]));continue
  data=read(dest/'ledger.json')
  with (dest/'acceptance.csv').open(encoding='utf-8-sig') as f:records={x[0]:x[5]for x in list(csv.reader(f))[1:] if x[0] in ('MED-03','MED-05','VM-27')}
  report.append(dict(scenario=scenario,code=p.returncode,acceptance=records,ignored=data['ignored'][:1],n=data['verified_files']))
print([(q['scenario'],q.get('acceptance'),q['code']) for q in report])
out.write_text(json.dumps(report,ensure_ascii=False,indent=1),encoding='utf-8')
