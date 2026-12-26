"""等 desktop-rust 工作流跑完，打印各 job/step 结论，下载指定产物。
用法: python3 devtools/gh_wait_desktop.py <run_id> <out_dir> [artifact ...]"""
import io, json, sys, time, urllib.request, zipfile
API = 'https://api.github.com/repos/tanghuo1/valmoments-manager'
H = {'Accept': 'application/vnd.github+json', 'User-Agent': 'hark'}
def get(url, raw=False):
    with urllib.request.urlopen(urllib.request.Request(url, headers=H)) as r:
        b = r.read()
    return b if raw else json.loads(b)
rid, out = sys.argv[1], sys.argv[2]
want = sys.argv[3:]
for _ in range(400):
    run = get(f'{API}/actions/runs/{rid}')
    if run['status'] == 'completed':
        break
    time.sleep(15)
print('run', rid, run['status'], run['conclusion'])
for j in get(run['jobs_url'] + '?per_page=50')['jobs']:
    print('JOB', j['name'], j['conclusion'])
    for s in j['steps']:
        if s['conclusion'] not in ('success', 'skipped'):
            print('   STEP', s['name'], s['conclusion'])
    if j['conclusion'] == 'failure':
        try:
            log = get(f"{API}/actions/jobs/{j['id']}/logs", raw=True).decode('utf-8', 'replace')
            print(log[-5000:])
        except Exception as e:
            print('log err', e)
for a in get(run['artifacts_url'])['artifacts']:
    print('ARTIFACT', a['name'], a['size_in_bytes'])
    if a['name'] in want:
        z = get(a['archive_download_url'], raw=True)
        zipfile.ZipFile(io.BytesIO(z)).extractall(f"{out}/{a['name']}")
