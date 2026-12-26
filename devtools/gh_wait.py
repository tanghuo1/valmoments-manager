"""等最新一次 Actions 构建结束，成功则下载安装包到 out 目录。
用法: python3 devtools/gh_wait.py <commit_sha> <out_dir>"""
import io, json, sys, time, urllib.request, zipfile

API = 'https://api.github.com/repos/tanghuo1/valmoments-manager'
H = {'Accept': 'application/vnd.github+json', 'User-Agent': 'hark'}


def get(url, raw=False):
    with urllib.request.urlopen(urllib.request.Request(url, headers=H)) as r:
        b = r.read()
    return b if raw else json.loads(b)


sha, out = sys.argv[1], sys.argv[2]
run = None
for _ in range(220):
    runs = get(API + '/actions/runs?head_sha=' + sha)['workflow_runs']
    if runs:
        run = runs[0]
        if run['status'] == 'completed':
            break
    time.sleep(5)
print('run', run and run['id'], run and run['status'], run and run['conclusion'])
if not run or run['conclusion'] != 'success':
    if run:
        for j in get(run['jobs_url'])['jobs']:
            for s in j['steps']:
                print(s['name'], s['conclusion'])
            try:
                print(get(API + '/actions/jobs/%d/logs' % j['id'], raw=True).decode('utf-8', 'replace')[-6000:])
            except Exception as e:
                print('log err', e)
    sys.exit(1)
arts = get(run['artifacts_url'])['artifacts']
for a in arts:
    z = get(a['archive_download_url'], raw=True)
    zipfile.ZipFile(io.BytesIO(z)).extractall(out)
    print('artifact', a['name'], a['size_in_bytes'])
