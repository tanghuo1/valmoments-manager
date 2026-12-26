"""把 ValMoments 源码（旧版 + desktop/ + docs/）提交到指定分支（Git Data API）。
用法: python3 devtools/gh_push_branch.py ValMoments rust-rewrite "提交说明"
分支不存在时从 main 创建。token 由 github-valmoments 在 api.github.com 上注入。"""
import base64, hashlib, json, os, sys, urllib.request, urllib.error

REPO = 'tanghuo1/valmoments-manager'
API = 'https://api.github.com/repos/' + REPO
INCLUDE_TOP = ['valmoments', 'LICENSE-lucide.txt', 'installer', '.github', 'run.py', 'requirements.txt', 'README.txt',
               'start.bat', 'build_exe.bat', 'android', 'desktop', 'docs', 'devtools']
SKIP_DIRS = {'__pycache__', 'build', '.gradle', 'node_modules', 'target', 'dist', '.svelte-kit', 'gen', 'ffmpeg-bin', 'artifacts'}


def req(method, url, body=None):
    data = json.dumps(body).encode() if body is not None else None
    r = urllib.request.Request(url, data=data, method=method, headers={
        'Accept': 'application/vnd.github+json', 'User-Agent': 'hark', 'Content-Type': 'application/json'})
    with urllib.request.urlopen(r) as resp:
        return json.loads(resp.read() or b'{}')


def files(root):
    for top in INCLUDE_TOP:
        p = os.path.join(root, top)
        if os.path.isfile(p):
            yield top
        elif os.path.isdir(p):
            for d, dn, fn in os.walk(p):
                dn[:] = [x for x in dn if x not in SKIP_DIRS]
                for f in fn:
                    if f.endswith('.pyc'):
                        continue
                    yield os.path.relpath(os.path.join(d, f), root).replace(os.sep, '/')


def git_sha(content):
    return hashlib.sha1(b'blob %d\0' % len(content) + content).hexdigest()


def main():
    root, branch, msg = sys.argv[1], sys.argv[2], sys.argv[3]
    try:
        head = req('GET', API + '/git/ref/heads/' + branch)['object']['sha']
    except urllib.error.HTTPError:
        head = req('GET', API + '/git/ref/heads/main')['object']['sha']
        req('POST', API + '/git/refs', {'ref': 'refs/heads/' + branch, 'sha': head})
    base_tree = req('GET', API + '/git/commits/' + head)['tree']['sha']
    existing = {e['path']: e['sha'] for e in req('GET', API + '/git/trees/%s?recursive=1' % base_tree)['tree'] if e['type'] == 'blob'}
    tree, n_up = [], 0
    local = set(files(root))
    # 删除：仅限本脚本管理的新目录（desktop/、docs/rewrite/），本地已不存在的文件
    for path in existing:
        if path.startswith(('desktop/', 'docs/rewrite/')) and path not in local:
            tree.append({'path': path, 'mode': '100644', 'type': 'blob', 'sha': None})
    for rel in local:
        content = open(os.path.join(root, rel), 'rb').read()
        mode = '100755' if rel.endswith(('.sh',)) else '100644'
        s = git_sha(content)
        if existing.get(rel) == s:
            continue
        b = req('POST', API + '/git/blobs', {'content': base64.b64encode(content).decode(), 'encoding': 'base64'})
        tree.append({'path': rel, 'mode': mode, 'type': 'blob', 'sha': b['sha']})
        n_up += 1
    if not tree:
        print('nothing to push', head)
        return
    t = req('POST', API + '/git/trees', {'base_tree': base_tree, 'tree': tree})
    c = req('POST', API + '/git/commits', {'message': msg, 'tree': t['sha'], 'parents': [head]})
    req('PATCH', API + '/git/refs/heads/' + branch, {'sha': c['sha']})
    print('pushed', c['sha'], n_up, 'files')


if __name__ == '__main__':
    main()
