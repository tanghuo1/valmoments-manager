# -*- coding: utf-8 -*-
"""维护助手的后台：安装 Node.js + pi（按需下载，不进安装包）、启动 pi 的 RPC 进程、本机桥接口。

不依赖 Qt，方便单独测试。界面在 agent_ui.py，软件专用工具的实现在 agent_tools.py。

目录（都在 %LOCALAPPDATA%\\ValMomentsManager\\agent 下）：
  node\\           便携版 Node.js（系统里已有 22.19+ 就直接用系统的）
  pkg\\            npm 装的 pi（@earendil-works/pi-coding-agent，固定版本）
  home\\           pi 的配置目录（--agent-dir）：settings.json、models.json、扩展、提示词
"""
import base64
import hashlib
import json
import os
import re
import secrets
import shutil
import subprocess
import sys
import threading
import time
import urllib.error
import urllib.request
import zipfile
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

try:
    from . import agent_ext
except ImportError:
    from valmoments import agent_ext

LOCAL = os.path.join(os.environ.get('LOCALAPPDATA') or os.path.expanduser('~'), 'ValMomentsManager')
AGENT_DIR = os.path.join(LOCAL, 'agent')
NODE_DIR = os.path.join(AGENT_DIR, 'node')
PKG_DIR = os.path.join(AGENT_DIR, 'pkg')
HOME = os.path.join(AGENT_DIR, 'home')
MARK = os.path.join(AGENT_DIR, 'installed.json')

IS_WIN = sys.platform.startswith('win')
NO_WIN = 0x08000000 if IS_WIN else 0

PI_PACKAGE = '@earendil-works/pi-coding-agent'
PI_VERSION = '1.10.0'
NODE_VERSION = 'v22.24.0'
NODE_MIN = (22, 19)
# 国内优先用 npmmirror（阿里云 CDN），不通再走官方
NODE_MIRRORS = ('https://cdn.npmmirror.com/binaries/node', 'https://nodejs.org/dist')
NPM_REGISTRIES = ('https://registry.npmmirror.com', 'https://registry.npmjs.org')

# 模型服务商：(pi 里的 id, 显示名, 密钥环境变量, 推荐模型, 申请密钥的网址)
PROVIDERS = [
    ('deepseek', 'DeepSeek（深度求索）', 'DEEPSEEK_API_KEY', ['deepseek-flash', 'deepseek-v4-pro'],
     'https://platform.deepseek.com/api_keys'),
    ('moonshotai-cn', 'Kimi（月之暗面）', 'MOONSHOT_API_KEY', ['kimi-k2.6', 'kimi-k3', 'kimi-k3.1-pro'],
     'https://platform.moonshot.cn/console/api-keys'),
    ('zai-coding-cn', '智谱 GLM（编程套餐）', 'ZAI_CODING_CN_API_KEY', ['glm-5.3-flash', 'glm-5.3', 'glm-5.4'],
     'https://bigmodel.cn/usercenter/proj-mgmt/apikeys'),
    ('minimax-cn', 'MiniMax', 'MINIMAX_CN_API_KEY', ['MiniMax-M2.7', 'MiniMax-M3'],
     'https://platform.minimaxi.com/user-center/basic-information/interface-key'),
    ('openrouter', 'OpenRouter', 'OPENROUTER_API_KEY', ['anthropic/claude-haiku-4.5', 'openai/gpt-5-mini'],
     'https://openrouter.ai/keys'),
    ('magpie', 'Magpie（本机模型网关）', 'VM_CUSTOM_KEY', [], 'https://usemagpie.ai/docs/zh/integrate'),
    ('custom', '其他（OpenAI 兼容接口）', 'VM_CUSTOM_KEY', [], ''),
]
MAGPIE_DEFAULT_PORT = 3425


def magpie_port():
    """magpie 的端口：~/.config/magpie/settings.json 里的 port（设了 XDG_CONFIG_HOME 就在那下面），默认 3425。"""
    base = os.environ.get('XDG_CONFIG_HOME') or os.path.join(os.path.expanduser('~'), '.config')
    try:
        with open(os.path.join(base, 'magpie', 'settings.json'), 'r', encoding='utf-8') as f:
            port = int(json.load(f).get('port') or MAGPIE_DEFAULT_PORT)
            if 0 < port < 65536:
                return port
    except Exception:
        pass
    return MAGPIE_DEFAULT_PORT


def magpie_detect(key='', timeout=2.0):
    """找本机的 magpie 网关。返回 {'ok', 'url', 'version', 'models', 'error'}。只读，不改 magpie 的任何东西。"""
    port = magpie_port()
    root = 'http://127.0.0.1:%d' % port
    res = {'ok': False, 'url': root + '/v1', 'port': port, 'version': '', 'models': [], 'error': ''}
    op = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    try:
        with op.open(root + '/api/hello', timeout=timeout) as r:
            j = json.loads(r.read().decode('utf-8', 'ignore') or '{}')
        if j.get('name') != 'magpie':
            res['error'] = '端口 %d 上的不是 magpie' % port
            return res
        res['version'] = str(j.get('version') or '')
    except Exception:
        res['error'] = '没找到 magpie：确认它已经打开（应用或 magpie serve），端口 %d' % port
        return res
    res['ok'] = True
    try:
        req = urllib.request.Request(root + '/v1/models', headers={'Authorization': 'Bearer ' + (key or 'magpie')})
        with op.open(req, timeout=timeout + 2) as r:
            j = json.loads(r.read().decode('utf-8', 'ignore') or '{}')
        ids = [str(m.get('id')) for m in (j.get('data') or []) if isinstance(m, dict) and m.get('id')]
        res['models'] = sorted(set(ids), key=lambda x: (x.startswith('group/'), x.lower()))
    except urllib.error.HTTPError as ex:
        res['error'] = '网关拒绝了密钥（%s）：magpie 设了网关 Key 的话要填那个' % ex.code if ex.code in (401, 403) \
            else '读模型列表失败：HTTP %s' % ex.code
    except Exception as ex:
        res['error'] = '读模型列表失败：%s' % ex
    return res


def provider(pid):
    for p in PROVIDERS:
        if p[0] == pid:
            return p
    return PROVIDERS[0]


_log = None


def set_logger(lg):
    global _log
    _log = lg


def log(level, msg, *a):
    if _log is not None:
        getattr(_log, level)(msg, *a)


# ====================================================================== 密钥加密（Windows DPAPI，只有本机本用户能解开）

def protect(text):
    if not text:
        return ''
    data = text.encode('utf-8')
    if IS_WIN:
        try:
            return 'dpapi:' + base64.b64encode(_dpapi(data, True)).decode()
        except Exception:
            pass
    return 'b64:' + base64.b64encode(data).decode()


def unprotect(blob):
    if not blob:
        return ''
    try:
        kind, b = blob.split(':', 1)
        raw = base64.b64decode(b)
        if kind == 'dpapi':
            return _dpapi(raw, False).decode('utf-8')
        return raw.decode('utf-8')
    except Exception:
        return ''


def _dpapi(data, encrypt):
    import ctypes
    from ctypes import wintypes

    class BLOB(ctypes.Structure):
        _fields_ = [('cbData', wintypes.DWORD), ('pbData', ctypes.POINTER(ctypes.c_char))]

    buf = ctypes.create_string_buffer(data, len(data))
    src = BLOB(len(data), ctypes.cast(buf, ctypes.POINTER(ctypes.c_char)))
    dst = BLOB()
    crypt = ctypes.windll.crypt32
    fn = crypt.CryptProtectData if encrypt else crypt.CryptUnprotectData
    ok = fn(ctypes.byref(src), None, None, None, None, 0x01, ctypes.byref(dst))   # UI_FORBIDDEN
    if not ok:
        raise OSError('DPAPI 失败')
    try:
        return ctypes.string_at(dst.pbData, dst.cbData)
    finally:
        ctypes.windll.kernel32.LocalFree(dst.pbData)


# ====================================================================== 安装

def _ver_tuple(s):
    m = re.search(r'v?(\d+)\.(\d+)\.(\d+)', s or '')
    return tuple(int(x) for x in m.groups()) if m else (0, 0, 0)


def _node_exe_in(d):
    p = os.path.join(d, 'node.exe' if IS_WIN else 'bin/node')
    if not IS_WIN and not os.path.isfile(p):
        p = os.path.join(d, 'node')
    return p if os.path.isfile(p) else None


def system_node():
    exe = shutil.which('node')
    if not exe:
        return None
    try:
        r = subprocess.run([exe, '--version'], capture_output=True, text=True, timeout=10, creationflags=NO_WIN)
        if _ver_tuple(r.stdout)[:2] >= NODE_MIN:
            return exe
    except Exception:
        pass
    return None


def node_exe():
    try:
        with open(MARK, 'r', encoding='utf-8') as f:
            n = json.load(f).get('node')
        if n and os.path.isfile(n):
            return n
    except Exception:
        pass
    return _node_exe_in(NODE_DIR) or system_node()


def pi_cli():
    p = os.path.join(PKG_DIR, 'node_modules', *PI_PACKAGE.split('/'), 'dist', 'cli.js')
    return p if os.path.isfile(p) else None


def installed():
    return bool(node_exe() and pi_cli() and os.path.isfile(MARK))


def _dir_size(d):
    total = 0
    for root, _dirs, files in os.walk(d):
        for f in files:
            try:
                total += os.path.getsize(os.path.join(root, f))
            except OSError:
                pass
    return total


def _proxy_env(proxy):
    env = {}
    if proxy:
        for k in ('HTTP_PROXY', 'HTTPS_PROXY', 'http_proxy', 'https_proxy'):
            env[k] = proxy
    env['NO_PROXY'] = env['no_proxy'] = '127.0.0.1,localhost,::1'
    return env


def _urlopen(url, proxy='', timeout=30):
    if proxy:
        opener = urllib.request.build_opener(urllib.request.ProxyHandler({'http': proxy, 'https': proxy}))
        return opener.open(urllib.request.Request(url, headers={'User-Agent': 'ValMoments'}), timeout=timeout)
    return urllib.request.urlopen(urllib.request.Request(url, headers={'User-Agent': 'ValMoments'}), timeout=timeout)


class Installer:
    """下载 Node.js、npm 安装 pi。step(text, fraction 或 None) 汇报进度，cancel() 返回 True 时中止。"""

    def __init__(self, step=None, cancel=None, proxy=''):
        self.step = step or (lambda t, f=None: None)
        self.cancel = cancel or (lambda: False)
        self.proxy = proxy

    def _check(self):
        if self.cancel():
            raise InterruptedError('已取消')

    def run(self):
        os.makedirs(AGENT_DIR, exist_ok=True)
        node = _node_exe_in(NODE_DIR) or system_node()
        if node:
            self.step('① 已有 Node.js 运行环境', 0.3)
        else:
            node = self._get_node()
        self._check()
        self._install_pi(node)
        self._check()
        self.step('③ 检查 pi 能不能启动…', 0.95)
        r = subprocess.run([node, pi_cli(), '--version'], capture_output=True, text=True, timeout=60,
                           encoding='utf-8', errors='ignore', creationflags=NO_WIN,
                           env=dict(os.environ, PI_OFFLINE='1', **_proxy_env(self.proxy)))
        ver = (r.stdout or r.stderr).strip().splitlines()[-1:] if (r.stdout or r.stderr) else []
        if r.returncode != 0:
            raise RuntimeError('pi 启动失败：%s' % ((r.stderr or r.stdout).strip()[-300:]))
        with open(MARK, 'w', encoding='utf-8') as f:
            json.dump({'node': node, 'pi': PI_VERSION, 'pi_reported': ver[0] if ver else '', 'ts': int(time.time())}, f)
        log('info', '维护助手：安装完成（node=%s，pi %s）', node, PI_VERSION)
        self.step('✓ 安装完成', 1.0)

    # ---- Node
    def _get_node(self):
        name = 'node-%s-win-x64.zip' % NODE_VERSION
        last = None
        for base in NODE_MIRRORS:
            url = '%s/%s/%s' % (base, NODE_VERSION, name)
            try:
                want = None
                try:
                    with _urlopen('%s/%s/SHASUMS256.txt' % (base, NODE_VERSION), self.proxy, 20) as r:
                        for line in r.read().decode('utf-8', 'ignore').splitlines():
                            if line.strip().endswith(name):
                                want = line.split()[0]
                except Exception:
                    pass
                tmp = os.path.join(AGENT_DIR, name + '.part')
                h = hashlib.sha256()
                with _urlopen(url, self.proxy, 30) as r, open(tmp, 'wb') as f:
                    total = int(r.headers.get('Content-Length') or 0) or 36_000_000
                    got = 0
                    t0 = time.time()
                    while True:
                        self._check()
                        b = r.read(256 * 1024)
                        if not b:
                            break
                        f.write(b)
                        h.update(b)
                        got += len(b)
                        sp = got / max(0.1, time.time() - t0) / 1e6
                        self.step('① 下载 Node.js 运行环境 %.0f / %.0f MB（%.1f MB/s）' % (got / 1e6, total / 1e6, sp),
                                  0.3 * got / total)
                if want and h.hexdigest() != want:
                    raise RuntimeError('Node.js 文件校验不对，可能下载坏了')
                self.step('① 解压 Node.js…', 0.3)
                self._unzip_node(tmp)
                os.remove(tmp)
                exe = _node_exe_in(NODE_DIR)
                if not exe:
                    raise RuntimeError('解压后没找到 node.exe')
                log('info', '维护助手：Node.js %s 已下载（%s）', NODE_VERSION, base)
                return exe
            except InterruptedError:
                raise
            except Exception as ex:
                last = ex
                log('warning', '维护助手：从 %s 下载 Node.js 失败：%s', base, ex)
        raise RuntimeError('Node.js 下载失败：%s' % last)

    @staticmethod
    def _unzip_node(zpath):
        shutil.rmtree(NODE_DIR, ignore_errors=True)
        os.makedirs(NODE_DIR, exist_ok=True)
        with zipfile.ZipFile(zpath) as z:
            for info in z.infolist():
                parts = info.filename.split('/', 1)
                if len(parts) < 2 or not parts[1]:
                    continue
                rel = parts[1]
                # 只要 node.exe 和 npm（npx、corepack、文档都不要）
                if not (rel == 'node.exe' or rel.startswith('node_modules/npm/')):
                    continue
                dst = os.path.join(NODE_DIR, *rel.split('/'))
                if info.is_dir():
                    os.makedirs(dst, exist_ok=True)
                    continue
                os.makedirs(os.path.dirname(dst), exist_ok=True)
                with z.open(info) as src, open(dst, 'wb') as out:
                    shutil.copyfileobj(src, out, 1024 * 1024)

    # ---- pi
    def _npm_cli(self, node):
        cands = [os.path.join(NODE_DIR, 'node_modules', 'npm', 'bin', 'npm-cli.js')]
        d = os.path.dirname(os.path.realpath(node))
        cands += [os.path.join(d, 'node_modules', 'npm', 'bin', 'npm-cli.js'),
                  os.path.join(d, '..', 'lib', 'node_modules', 'npm', 'bin', 'npm-cli.js')]
        for c in cands:
            if os.path.isfile(c):
                return os.path.normpath(c)
        return None

    def _install_pi(self, node):
        npm = self._npm_cli(node)
        if not npm:
            raise RuntimeError('没找到 npm')
        os.makedirs(PKG_DIR, exist_ok=True)
        pj = os.path.join(PKG_DIR, 'package.json')
        if not os.path.isfile(pj):
            with open(pj, 'w', encoding='utf-8') as f:
                json.dump({'name': 'valmoments-agent', 'private': True}, f)
        last = ''
        for reg in NPM_REGISTRIES:
            self._check()
            cmd = [node, npm, 'install', '--prefix', PKG_DIR, '--no-audit', '--no-fund', '--ignore-scripts',
                   '--omit=dev', '--loglevel=error', '--registry', reg, '%s@%s' % (PI_PACKAGE, PI_VERSION)]
            env = dict(os.environ, **_proxy_env(self.proxy))
            env['npm_config_cache'] = os.path.join(AGENT_DIR, 'npm-cache')
            env['npm_config_update_notifier'] = 'false'
            p = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
                                 encoding='utf-8', errors='ignore', creationflags=NO_WIN, env=env, cwd=PKG_DIR)
            out = []
            t = threading.Thread(target=lambda: out.extend(p.stdout.readlines()), daemon=True)
            t.start()
            t0 = time.time()
            nm = os.path.join(PKG_DIR, 'node_modules')
            while p.poll() is None:
                if self.cancel():
                    p.kill()
                    raise InterruptedError('已取消')
                mb = _dir_size(nm) / 1e6 if os.path.isdir(nm) else 0
                self.step('② 安装 pi 智能体（%s）… 已装 %.0f MB，%d 秒' % (
                    'npmmirror 国内源' if 'npmmirror' in reg else '官方源', mb, time.time() - t0),
                    0.3 + 0.62 * min(1.0, mb / 120.0))
                time.sleep(0.8)
            t.join(3)
            if p.returncode == 0 and pi_cli():
                shutil.rmtree(os.path.join(AGENT_DIR, 'npm-cache'), ignore_errors=True)
                return
            last = ''.join(out[-8:]).strip()
            log('warning', '维护助手：npm 安装失败（%s）：%s', reg, last[-500:])
        raise RuntimeError('pi 安装失败：%s' % (last[-300:] or '未知错误'))


def uninstall():
    shutil.rmtree(AGENT_DIR, ignore_errors=True)


# ====================================================================== 配置文件

SYSTEM_PROMPT = """你是「无畏契约精彩瞬间管理器」（Windows 桌面软件）内置的维护助手，运行在用户自己的电脑上。

## 你的职责
日常维护和基础修复：视频库扫描、手机互传（下载慢、连不上、断线）、拉伸版转码、缓存清理、日志排查、软件设置。
用户说的「软件」就是这个精彩瞬间管理器。

## 工作方式
- 先用 vm_status 体检，再按需用 vm_logs / vm_transfer / vm_stretch / vm_clips / vm_maintain / vm_config。
- 只读的检查直接做；需要确认的改动软件会自己弹窗问用户，你不用再口头问一遍，直接调用工具即可（被拒绝就换办法或说明）。
- 文件管理（看、找、查重、删、移动、复制、改名）用 vm_files；读文本文件内容用 read，看文件夹也可以用 ls；
  改配置/文本用 edit 或 write；vm_* 和这些都做不到时才用 powershell，命令要简短、只做必要的事。
- 用户让你整理、删除视频时照做：先用 vm_files / vm_clips 列出要动的文件（数量、总大小），再执行；删除默认进回收站。
  用户没说要删的东西不要删；拿不准范围时先列清单问一句。改完视频目录软件会自动重新扫描。
- 软件安装目录里是打包好的程序（_internal、.exe），改了会坏，修复问题优先改设置、清缓存、重启服务；不要动 Windows 系统设置。
- 当前权限：{perm}
- 需要改软件代码才能解决的大问题（新功能、界面改版、程序崩溃、接口不兼容），直接说明「这个需要开发者处理」，
  并给出一段可以直接复制给开发者的问题描述：现象、版本号、相关日志原文（关键几行）、已经试过什么。

## 回答要求
- 简体中文，简洁直接：先给结论，再给原因和建议，必要时用短列表。不要长篇大论，不要重复工具的原始输出。
- 数字要具体（速度 MB/s、大小 MB、数量），日期用 2026-12-21 这样的格式。
- 不要编造你没查到的信息；查不到就说查不到，并说下一步怎么查。

## 软件知识
- 视频来源：无畏契约（国服）客户端「精彩时刻」录像，以及用户手动添加的目录；软件会识别三杀/四杀/五杀等类型。
- 手机互传：软件内置 HTTP 服务（默认端口 53418）。线路有三种：同一个 Wi-Fi 走局域网（最快）；
  有公网 IPv6 时手机可以直连（速度取决于家里宽带的上行带宽）；否则走用户自己域名上的 Cloudflare 隧道（国内到 Cloudflare 线路慢，常见 0.3~3 MB/s）。
  手机 App 下载是 4 条连接并发、4MB 一段、断点续传。日志里「发到手机[线路 IP]」大约每 64MB 记一行单条连接的速度，手机同时开 4 条，总速度约是单条的 4 倍。
- 拉伸版：把 4:3 录像拉满成 16:9。「快速」模式不重新编码，只改显示比例（几秒完成，画质无损，少数播放器可能不认）；
  「重新编码」模式用显卡/系统编码器真正拉宽（慢，任何播放器都正确）。
- 速度判断参考：局域网一般 10~60 MB/s；IPv6 直连 ≈ 宽带上行（100 兆上行约 11 MB/s，30 兆约 3.5 MB/s）。

## 本机路径
{paths}
"""


PERMS = [
    ('ask', '谨慎', '读文件不用问；删、改、移动任何文件和运行命令都先问你。删除默认进回收站。'),
    ('managed', '标准（推荐）', '视频、对局回放和软件自己的文件可以直接查看、删除（进回收站）、移动、改名，不用问；'
                             '其他位置的改动、永久删除、一次删 30 个以上、运行命令会先问你。'),
    ('full', '完全访问', '电脑上的文件都能直接读写删改、运行命令，都不问；系统目录、整个磁盘和格式化之类的危险命令仍然会先问。删除默认进回收站。'),
]


def perm_level(cfg):
    v = cfg.get('agent_perm')
    return v if v in ('ask', 'managed', 'full') else 'managed'


def write_home(cfg, paths_text):
    """写 pi 的配置目录：settings.json、models.json（自定义接口）、扩展、系统提示。"""
    os.makedirs(HOME, exist_ok=True)
    ext_dir = os.path.join(HOME, 'vm')
    os.makedirs(ext_dir, exist_ok=True)
    ext = os.path.join(ext_dir, 'valmoments.ts')
    with open(ext, 'w', encoding='utf-8') as f:
        f.write(agent_ext.EXT_TS)
    prompt = os.path.join(ext_dir, 'system.md')
    with open(prompt, 'w', encoding='utf-8') as f:
        lv = perm_level(cfg)
        f.write(SYSTEM_PROMPT.replace('{paths}', paths_text)
                .replace('{perm}', next(p[1] + '——' + p[2] for p in PERMS if p[0] == lv)))
    settings = {'quietStartup': True}
    if IS_WIN:
        settings['defaultTools'] = ['read', 'ls', 'powershell', 'edit', 'write']
    with open(os.path.join(HOME, 'settings.json'), 'w', encoding='utf-8') as f:
        json.dump(settings, f, ensure_ascii=False, indent=2)
    models = {'providers': {}}
    pid = cfg.get('agent_provider')
    if pid == 'custom' and cfg.get('agent_base_url'):
        models['providers']['custom'] = {
            'baseUrl': cfg['agent_base_url'].rstrip('/'), 'api': 'openai-completions', 'apiKey': '$VM_CUSTOM_KEY',
            'models': [{'id': cfg.get('agent_model') or 'default'}]}
    elif pid == 'magpie':
        # magpie 网关讲 OpenAI Chat 协议，模型名是「供应商/模型」或 group/<id>
        models['providers']['magpie'] = {
            'baseUrl': 'http://127.0.0.1:%d/v1' % magpie_port(), 'api': 'openai-completions',
            'apiKey': '$VM_CUSTOM_KEY', 'models': [{'id': cfg.get('agent_model') or 'default'}]}
    with open(os.path.join(HOME, 'models.json'), 'w', encoding='utf-8') as f:
        json.dump(models, f, ensure_ascii=False, indent=2)
    return ext, prompt


# ====================================================================== pi 进程（RPC）

class PiClient:
    """pi --mode rpc 子进程。on_record(dict) 在读线程里回调，on_exit(code, stderr_tail) 进程退出时回调。"""

    def __init__(self, on_record, on_exit):
        self.on_record = on_record
        self.on_exit = on_exit
        self.proc = None
        self._wlock = threading.Lock()
        self._err = []
        self._stopping = False
        self._seq = 0

    @property
    def alive(self):
        return self.proc is not None and self.proc.poll() is None

    def start(self, cfg, bridge_url, bridge_token, paths_text, managed=None):
        node, cli = node_exe(), pi_cli()
        if not (node and cli):
            raise RuntimeError('维护助手还没安装')
        pid = cfg.get('agent_provider') or 'deepseek'
        prov = provider(pid)
        key = unprotect(cfg.get('agent_key_' + pid, '')) or ('magpie' if pid == 'magpie' else '')
        model = cfg.get('agent_model') or (prov[3][0] if prov[3] else '')
        if not key:
            raise RuntimeError('还没填 API 密钥')
        if not model:
            raise RuntimeError('还没选模型')
        ext, prompt = write_home(cfg, paths_text)
        args = [node, cli, '--mode', 'rpc', '--agent-dir', HOME, '--no-session', '-e', ext, '-nc', '-ns',
                '--append-system-prompt', prompt, '--model', '%s/%s' % (pid, model)]
        args += ['--tools', '-bash,+powershell,+ls'] if IS_WIN else ['--tools', '-bash,+ls']
        env = dict(os.environ)
        env.update(_proxy_env(cfg.get('agent_proxy', '')))
        env.update({prov[2]: key, 'VM_BRIDGE': bridge_url, 'VM_BRIDGE_TOKEN': bridge_token,
                    'VM_PERM': perm_level(cfg), 'VM_MANAGED': json.dumps(managed or [], ensure_ascii=False),
                    'PI_OFFLINE': '1', 'PI_SKIP_VERSION_CHECK': '1', 'NODE_NO_WARNINGS': '1'})
        self._err = []
        self._stopping = False
        self.proc = subprocess.Popen(args, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                     cwd=LOCAL if os.path.isdir(LOCAL) else None, env=env, creationflags=NO_WIN)
        log('info', '维护助手：pi 已启动（%s/%s，pid %s）', pid, model, self.proc.pid)
        threading.Thread(target=self._read_out, args=(self.proc,), daemon=True).start()
        threading.Thread(target=self._read_err, args=(self.proc,), daemon=True).start()

    def _read_out(self, proc):
        buf = b''
        while True:
            try:
                chunk = proc.stdout.read1(65536) if hasattr(proc.stdout, 'read1') else proc.stdout.read(4096)
            except Exception:
                chunk = b''
            if not chunk:
                break
            buf += chunk
            # 严格按 \n 分行（JSON 里可能有 U+2028，不能用通用的按行读取）
            while b'\n' in buf:
                line, buf = buf.split(b'\n', 1)
                line = line.rstrip(b'\r')
                if not line.strip():
                    continue
                try:
                    rec = json.loads(line.decode('utf-8'))
                except Exception:
                    continue
                try:
                    self.on_record(rec)
                except Exception as ex:
                    log('warning', '维护助手：处理消息出错：%s', ex)
        code = proc.wait()
        if proc is self.proc:
            tail = ''.join(self._err[-20:]).strip()
            if not self._stopping:
                log('warning', '维护助手：pi 退出（%s）：%s', code, tail[-600:])
            try:
                self.on_exit(code, '' if self._stopping else tail)
            except Exception:
                pass

    def _read_err(self, proc):
        for raw in iter(proc.stderr.readline, b''):
            self._err = (self._err + [raw.decode('utf-8', 'ignore')])[-60:]

    def send(self, obj):
        if not self.alive:
            raise RuntimeError('维护助手没在运行')
        if 'id' not in obj and obj.get('type') != 'extension_ui_response':
            self._seq += 1
            obj = dict(obj, id='c%d' % self._seq)
        data = (json.dumps(obj, ensure_ascii=False) + '\n').encode('utf-8')
        with self._wlock:
            self.proc.stdin.write(data)
            self.proc.stdin.flush()
        return obj.get('id')

    def stop(self, wait=4.0):
        p = self.proc
        if not p:
            return
        self._stopping = True
        try:
            p.stdin.close()
        except Exception:
            pass
        try:
            p.wait(wait)
        except Exception:
            try:
                p.kill()
            except Exception:
                pass
        self.proc = None


# ====================================================================== 本机桥接口（给 pi 扩展调用软件功能）

class Bridge:
    """127.0.0.1 随机端口，带口令。handler(action, params) -> 结果（可 JSON 序列化），出错抛异常。"""

    def __init__(self, handler):
        self.handler = handler
        self.token = secrets.token_urlsafe(24)
        self.httpd = None
        self.url = ''

    def start(self):
        if self.httpd:
            return self.url
        bridge = self

        class H(BaseHTTPRequestHandler):
            protocol_version = 'HTTP/1.1'

            def log_message(self, *a):
                pass

            def _send(self, code, obj):
                b = json.dumps(obj, ensure_ascii=False, default=str).encode('utf-8')
                self.send_response(code)
                self.send_header('Content-Type', 'application/json; charset=utf-8')
                self.send_header('Content-Length', str(len(b)))
                self.end_headers()
                self.wfile.write(b)

            def do_POST(self):
                tok = self.headers.get('X-VM-Agent') or ''
                n = int(self.headers.get('Content-Length') or 0)
                body = self.rfile.read(n) if 0 < n < (1 << 20) else b''
                if not secrets.compare_digest(tok, bridge.token):
                    return self._send(401, {'ok': False, 'error': '口令不对'})
                try:
                    d = json.loads(body.decode('utf-8') or '{}')
                    res = bridge.handler(str(d.get('action', '')), d.get('params') or {})
                    self._send(200, {'ok': True, 'result': res})
                except Exception as ex:
                    log('warning', '维护助手工具出错（%s）：%s', body[:200], ex)
                    self._send(200, {'ok': False, 'error': str(ex) or ex.__class__.__name__})

        self.httpd = ThreadingHTTPServer(('127.0.0.1', 0), H)
        self.httpd.daemon_threads = True
        self.url = 'http://127.0.0.1:%d' % self.httpd.server_address[1]
        threading.Thread(target=self.httpd.serve_forever, daemon=True).start()
        return self.url

    def stop(self):
        if self.httpd:
            self.httpd.shutdown()
            self.httpd.server_close()
            self.httpd = None
