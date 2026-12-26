"""把 ValMoments 源码提交到 tanghuo1/valmoments-manager 的 main（Git Data API），触发 Actions 打安装包。
用法: python3 devtools/gh_push.py ValMoments "提交说明"
token 由 connect_service(github-valmoments) 在 api.github.com 上注入。"""
import base64, json, os, sys, urllib.request

REPO = 'tanghuo1/valmoments-manager'
API = 'https://api.github.com/repos/' + REPO
INCLUDE_TOP = ['valmoments', 'LICENSE-lucide.txt', 'installer', '.github', 'run.py', 'requirements.txt', 'README.txt',
               'start.bat', 'build_exe.bat', 'android']


def req(method, url, body=None):
    data = json.dumps(body).encode() if body is not None else None
    r = urllib.request.Request(url, data=data, method=method, headers={
        'Accept': 'application/vnd.github+json', 'User-Agent': 'hark',
        'Content-Type': 'application/json'})
    with urllib.request.urlopen(r) as resp:
        return json.loads(resp.read() or b'{}')


def files(root):
    for top in INCLUDE_TOP:
        p = os.path.join(root, top)
        if os.path.isfile(p):
            yield top
        elif os.path.isdir(p):
            for d, dn, fn in os.walk(p):
                dn[:] = [x for x in dn if x not in ('__pycache__', 'build', '.gradle')]
                for f in fn:
                    if f.endswith('.pyc'):
                        continue
                    yield os.path.relpath(os.path.join(d, f), root).replace(os.sep, '/')


def main():
    root, msg = sys.argv[1], sys.argv[2]
    head = req('GET', API + '/git/ref/heads/main')['object']['sha']
    base_tree = req('GET', API + '/git/commits/' + head)['tree']['sha']
    tree = []
    for rel in files(root):
        content = open(os.path.join(root, rel), 'rb').read()
        b = req('POST', API + '/git/blobs', {'content': base64.b64encode(content).decode(), 'encoding': 'base64'})
        tree.append({'path': rel, 'mode': '100644', 'type': 'blob', 'sha': b['sha']})
    t = req('POST', API + '/git/trees', {'base_tree': base_tree, 'tree': tree})
    c = req('POST', API + '/git/commits', {'message': msg, 'tree': t['sha'], 'parents': [head]})
    req('PATCH', API + '/git/refs/heads/main', {'sha': c['sha']})
    print('pushed', c['sha'], len(tree), 'files')


if __name__ == '__main__':
    main()
