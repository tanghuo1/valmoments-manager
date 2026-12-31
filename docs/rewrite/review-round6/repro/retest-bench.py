"""python retest-bench.py vmtest.exe desktop/tools/vmtest/src/bench.rs bench-review.json"""
import sys,json,subprocess,re,tempfile
from pathlib import Path
exe,rs,destination=map(Path,sys.argv[1:])
exe=str(exe.resolve())
src=rs.read_text(encoding='utf-8-sig').split('pub fn inject(',1)[-1].split('#[cfg(test)]')[0]
injections=re.findall(r'^\s*"([a-z_0-9]+)"\s*=>',src,re.M)
results=[]
def run(args):return subprocess.run([exe,*map(str,args)],capture_output=True,timeout=45)
def rd(f):return json.loads(f.read_text(encoding='utf-8-sig'))
for case in ['control']+injections+['half_tail_missing','repeated_job_ids','coincident_stress_points']:
 with tempfile.TemporaryDirectory()as temp:
  d=Path(temp);r=run(['bench-fixture',d]+([case] if case in injections else []))
  if r.returncode:raise RuntimeError((case,r.stderr[:200]))
  bf=d/'bench-play.json';mf=d/'perf-samples.json'
  b=rd(bf);s=rd(mf);p=b['perf02'];times={x['name']:x['t']for x in p['marks']}
  start,end=times['round1_start'],times['round1_end']
  if case=='repeated_job_ids':
   ids=[x['job_id']for x in p['cancels'] if x['round']==1]
   for i,c in enumerate(p['cancels']):c['job_id']=ids[i%5]
   bf.write_text(json.dumps(b),encoding='utf-8')
  if case=='half_tail_missing':
   s=[x for x in s if not start+(end-start)//2 < x['t']<=end]
   mf.write_text(json.dumps(s),encoding='utf-8')
  if case=='coincident_stress_points':
   for x in s:
    if start<x['t']<=end:x['t']=start+1000
   mf.write_text(json.dumps(s),encoding='utf-8')
  r=run(['analyze-bench',bf,mf,d/'out','0','8'])
  out=rd(d/'out'/'bench-cases.json')
  failed=[c['id'] for c in out['cases'] if c['status']!='PASS']
  v=sorted(set(x['t'] for x in s if start<=x['t']<=end))
  result=dict(case=case,rc=r.returncode,failed=failed,expected_result=(not failed and r.returncode==0)if case=='control' else bool(failed and r.returncode!=0))
  if case not in injections:result.update(unique_cancel_ids=len(set(x['job_id'] for x in p['cancels'])),stress_span_ms=v[-1]-v[0]if v else 0,expected_ms=end-start,distinct_stress_times=len(v))
  results.append(result)
destination.write_text(json.dumps(results,ensure_ascii=False,indent=1),encoding='utf-8')
print('cases',len(results),'built-in injections',len(injections),'detected',sum(x['expected_result'] for x in results if x['case'] in injections))
print([(x['case'],x['rc'],x['failed']) for x in results if x['case']not in injections or not x['expected_result']])
sys.exit(int(not all(x['expected_result'] for x in results)))
