# -*- coding: utf-8 -*-
"""电脑 ⇄ 手机互传：本地 HTTP 接口 + Cloudflare 隧道 + 拉伸版转码。

不依赖 Qt（界面在 transfer_ui.py），只用标准库，方便单独测试。

接口（全部要带 X-VM-Token 头，或 ?t= 参数）：
  GET  /api/ping                      不要 token，探活
  GET  /api/info                      电脑名、版本、视频数
  GET  /api/clips                     视频列表（JSON）
  GET  /api/thumb/<id>                封面 JPG
  GET  /api/prepare/<id>?v=stretch    拉伸版准备状态：ready / working(进度) / error
  GET  /api/file/<id>?v=orig|stretch  下载（支持 Range 断点续传）
  GET  /api/queue                     电脑「发到手机」的待领取列表
  POST /api/queue/<qid>/done          手机下载完成
  POST /api/upload/init               {"name","size"} -> {"uid","offset"}（同名同大小可续传）
  PUT  /api/upload/<uid>?offset=N     追加一片（每片 < 90MB，Cloudflare 免费版单次 100MB 上限）
  POST /api/upload/<uid>/finish       完成，返回保存路径
"""
import hashlib
import hmac
import json
import os
import re
import secrets
import shutil
import socket
import subprocess
import sys
import threading
import time
import urllib.parse
import urllib.request
from collections import deque
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

LOCAL = os.path.join(os.environ.get('LOCALAPPDATA') or os.path.expanduser('~'), 'ValMomentsManager')
CF_DIR = os.path.join(LOCAL, 'cloudflare')
BIN_DIR = os.path.join(LOCAL, 'bin')
STRETCH_DIR = os.path.join(LOCAL, 'stretch')
UP_TMP = os.path.join(LOCAL, 'upload_tmp')
QUEUE_PATH = os.path.join(LOCAL, 'send_queue.json')
CLOUDFLARED_URL = 'https://github.com/cloudflare/cloudflared/releases/latest/download/cloudflared-windows-amd64.exe'
NO_WIN = 0x08000000 if sys.platform.startswith('win') else 0   # CREATE_NO_WINDOW
DEFAULT_PORT = 53418
MAX_CHUNK = 95 * 1024 * 1024

_log = None


def set_logger(lg):
    global _log
    _log = lg


def log(level, msg, *a):
    if _log is not None:
        getattr(_log, level)(msg, *a)


def clip_id(path):
    return hashlib.md5(os.path.normcase(path).encode('utf-8')).hexdigest()[:16]


def app_dir():
    if getattr(sys, 'frozen', False):
        return os.path.dirname(sys.executable)
    return os.path.dirname(os.path.dirname(os.path.abspath(__file__)))


def ffmpeg_path():
    for p in (os.path.join(app_dir(), 'ffmpeg', 'ffmpeg.exe'), os.path.join(app_dir(), 'ffmpeg.exe')):
        if os.path.isfile(p):
            return p
    return shutil.which('ffmpeg')


def apk_path():
    p = os.path.join(app_dir(), 'android', 'ValMoments.apk')
    return p if os.path.isfile(p) else None


def apk_version():
    try:
        with open(os.path.join(app_dir(), 'android', 'version.txt'), 'r', encoding='utf-8') as f:
            return f.read().strip()
    except OSError:
        return ''


def lan_ips():
    ips = []
    try:
        s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        s.connect(('10.255.255.255', 1))
        ips.append(s.getsockname()[0])
        s.close()
    except OSError:
        pass
    try:
        for info in socket.getaddrinfo(socket.gethostname(), None, socket.AF_INET):
            ip = info[4][0]
            if ip not in ips and not ip.startswith('127.') and not ip.startswith('169.254.'):
                ips.append(ip)
    except OSError:
        pass
    return ips


def ipv6_addrs():
    """本机的公网 IPv6（2xxx/3xxx 开头）。手机在外面用 5G 时可以直接连，不绕 Cloudflare。"""
    out = []
    try:
        s = socket.socket(socket.AF_INET6, socket.SOCK_DGRAM)
        s.connect(('2400:3200::1', 53))      # 不会真的发包，只是让系统选一个出口地址
        out.append(s.getsockname()[0].split('%')[0])
        s.close()
    except OSError:
        pass
    try:
        for info in socket.getaddrinfo(socket.gethostname(), None, socket.AF_INET6):
            ip = info[4][0].split('%')[0]
            if ip not in out:
                out.append(ip)
    except OSError:
        pass
    return [ip for ip in out if ip[:1] in '23' and ':' in ip][:4]


def safe_name(name):
    name = os.path.basename(name or '').strip() or 'file'
    name = re.sub(r'[\\/:*?"<>|\x00-\x1f]', '_', name)
    return name[:180]


def unique_path(folder, name):
    base, ext = os.path.splitext(name)
    p = os.path.join(folder, name)
    i = 2
    while os.path.exists(p):
        p = os.path.join(folder, '%s (%d)%s' % (base, i, ext))
        i += 1
    return p


# ====================================================================== 拉伸版转码

class Stretcher:
    """把 4:3（或任意比例）的录像拉满成 16:9，和游戏里看到的一样。结果缓存，按需生成。"""

    ENCODERS = ('h264_nvenc', 'h264_amf', 'h264_mf')

    def __init__(self):
        self.lock = threading.Lock()
        self.jobs = {}          # key -> {'state','progress','error','out'}
        self._enc = None
        self._bsf = None
        self._sem = threading.Semaphore(1)
        # fast：不重新编码，只改视频的显示比例（几秒出结果，画质和原视频一模一样）
        # encode：真正把画面拉宽重新编码（所有播放器都认，但慢）
        self.mode = 'fast'

    def _key(self, path):
        try:
            st = os.stat(path)
            return clip_id(path) + '_%d_%d_%s' % (int(st.st_mtime), st.st_size, 'f1' if self.mode == 'fast' else 'v2')
        except OSError:
            return None

    def out_path(self, path):
        k = self._key(path)
        return os.path.join(STRETCH_DIR, k + '.mp4') if k else None

    def status(self, path):
        out = self.out_path(path)
        if out and os.path.isfile(out):
            return {'state': 'ready', 'progress': 1.0, 'size': os.path.getsize(out)}
        with self.lock:
            j = self.jobs.get(out)
            if j:
                return {k: v for k, v in j.items() if k != 'out'}
        return {'state': 'none', 'progress': 0.0}

    def ensure(self, path, duration_s=0):
        """开始生成（已有或进行中就不重复）。返回 status。"""
        st = self.status(path)
        if st['state'] in ('ready', 'working', 'queued'):
            return st
        out = self.out_path(path)
        if not out:
            return {'state': 'error', 'error': '文件不存在'}
        with self.lock:
            self.jobs[out] = {'state': 'queued', 'progress': 0.0, 'out': out}
        threading.Thread(target=self._run, args=(path, out, duration_s), daemon=True).start()
        return self.status(path)

    def _probe(self, ff, path):
        """用 ffmpeg -i 读源分辨率、时长、码率（精简版没有 ffprobe）。"""
        r = subprocess.run([ff, '-hide_banner', '-i', path], capture_output=True, text=True,
                           encoding='utf-8', errors='ignore', creationflags=NO_WIN)
        t = r.stderr
        w = h = 0
        m = re.search(r'Video:.*?(\d{2,5})x(\d{2,5})', t)
        if m:
            w, h = int(m.group(1)), int(m.group(2))
        dur = 0.0
        m = re.search(r'Duration: (\d+):(\d+):(\d+\.?\d*)', t)
        if m:
            dur = int(m.group(1)) * 3600 + int(m.group(2)) * 60 + float(m.group(3))
        br = 0
        m = re.search(r'bitrate: (\d+) kb/s', t)
        if m:
            br = int(m.group(1)) * 1000
        return w, h, dur, br

    def _has_bsf(self, ff, name):
        if self._bsf is None:
            r = subprocess.run([ff, '-hide_banner', '-bsfs'], capture_output=True, text=True,
                               encoding='utf-8', errors='ignore', creationflags=NO_WIN)
            self._bsf = r.stdout.split()
        return name in self._bsf

    def _codec(self, ff, path):
        r = subprocess.run([ff, '-hide_banner', '-i', path], capture_output=True, text=True,
                           encoding='utf-8', errors='ignore', creationflags=NO_WIN)
        m = re.search(r'Video: (\w+)', r.stderr)
        return m.group(1) if m else ''

    def _fast(self, ff, path, out, w, h):
        """只改 SPS 里的像素宽高比 + mp4 的 pasp，流复制，几秒完成。"""
        codec = self._codec(ff, path)
        bsf = {'h264': 'h264_metadata', 'hevc': 'hevc_metadata'}.get(codec)
        if not bsf or not self._has_bsf(ff, bsf):
            return '不支持快速拉伸（%s）' % (codec or '未知编码')
        from fractions import Fraction
        sar = Fraction(16 * h, 9 * w).limit_denominator(1000)
        tmp = out + '.part.mp4'
        cmd = [ff, '-hide_banner', '-y', '-i', path, '-map', '0', '-c', 'copy',
               '-bsf:v', '%s=sample_aspect_ratio=%d/%d' % (bsf, sar.numerator, sar.denominator),
               '-aspect', '16:9', '-movflags', '+faststart', tmp]
        self._set(out, state='working', progress=0.3, encoder='快速（不重编码）')
        t0 = time.time()
        r = subprocess.run(cmd, capture_output=True, text=True, encoding='utf-8', errors='ignore',
                           creationflags=NO_WIN)
        if r.returncode == 0 and os.path.isfile(tmp) and os.path.getsize(tmp) > 1000:
            os.replace(tmp, out)
            log('info', '拉伸（快速）：%s 显示比例改成 16:9（SAR %s），%.1f 秒',
                os.path.basename(path), sar, time.time() - t0)
            self._set(out, state='ready', progress=1.0, size=os.path.getsize(out))
            self._cleanup()
            return ''
        try:
            os.remove(tmp)
        except OSError:
            pass
        err = (r.stderr or '').strip().splitlines()[-3:]
        log('warning', '快速拉伸失败，改用重新编码：%s', ' | '.join(err)[-300:])
        return ' | '.join(err) or '失败'

    def _encoders(self, ff):
        if self._enc is None:
            r = subprocess.run([ff, '-hide_banner', '-encoders'], capture_output=True, text=True,
                               encoding='utf-8', errors='ignore', creationflags=NO_WIN)
            self._enc = [e for e in self.ENCODERS if e in r.stdout]
        return list(self._enc)

    def _run(self, path, out, duration_s):
        with self._sem:
            self._do(path, out, duration_s)

    def _set(self, out, **kw):
        with self.lock:
            j = self.jobs.setdefault(out, {'out': out})
            j.update(kw)

    def _do(self, path, out, duration_s):
        ff = ffmpeg_path()
        if not ff:
            self._set(out, state='error', error='缺少 ffmpeg')
            return
        os.makedirs(STRETCH_DIR, exist_ok=True)
        w, h, dur, br = self._probe(ff, path)
        dur = dur or duration_s or 0
        if not h:
            self._set(out, state='error', error='读不出视频分辨率')
            return
        if self.mode == 'fast' and w:
            if not self._fast(ff, path, out, w, h):
                return
        tw = int(round(h * 16 / 9 / 2)) * 2
        th = h - h % 2
        # 拉伸不增加画面信息，码率和原视频差不多即可（原来乘了 1.8 倍，3 分钟视频 355MB）
        bitrate = int(min(max((br or 6_000_000) * 1.05, 3_000_000), 12_000_000))
        tmp = out + '.part.mp4'
        last_err = ''
        for enc in self._encoders(ff) or ['h264_mf']:
            self._set(out, state='working', progress=0.0, encoder=enc)
            cmd = [ff, '-hide_banner', '-y', '-i', path,
                   '-vf', 'scale=%d:%d:flags=bicubic,setsar=1' % (tw, th),
                   '-c:v', enc, '-b:v', str(bitrate), '-maxrate', str(int(bitrate * 1.5)),
                   '-bufsize', str(bitrate * 2), '-pix_fmt', 'yuv420p']
            cmd += ['-c:a', 'copy', '-movflags', '+faststart', '-progress', 'pipe:1', '-nostats', tmp]
            log('info', '拉伸转码：%s → %dx%d，%s，%d kbps', os.path.basename(path), tw, th, enc, bitrate // 1000)
            try:
                p = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
                                     encoding='utf-8', errors='ignore', creationflags=NO_WIN)
                err_lines = []
                t = threading.Thread(target=lambda: err_lines.extend(p.stderr.readlines()), daemon=True)
                t.start()
                for line in p.stdout:
                    if line.startswith('out_time_us=') and dur > 0:
                        try:
                            us = int(line.split('=', 1)[1])
                            self._set(out, progress=max(0.0, min(0.99, us / 1e6 / dur)))
                        except ValueError:
                            pass
                p.wait()
                t.join(2)
                if p.returncode == 0 and os.path.isfile(tmp) and os.path.getsize(tmp) > 1000:
                    os.replace(tmp, out)
                    self._set(out, state='ready', progress=1.0, size=os.path.getsize(out))
                    self._cleanup()
                    return
                last_err = ''.join(err_lines[-6:]).strip()
                log('warning', '拉伸转码失败（%s）：%s', enc, last_err[-400:])
            except Exception as ex:
                last_err = str(ex)
                log('warning', '拉伸转码出错（%s）：%s', enc, ex)
            try:
                os.remove(tmp)
            except OSError:
                pass
            if enc == 'h264_mf':
                break
        self._set(out, state='error', error=last_err[-200:] or '转码失败')

    @staticmethod
    def _cleanup(max_bytes=3 * 1024 ** 3, max_age=7 * 86400):
        try:
            fs = [(os.path.getmtime(os.path.join(STRETCH_DIR, f)), os.path.getsize(os.path.join(STRETCH_DIR, f)),
                   os.path.join(STRETCH_DIR, f)) for f in os.listdir(STRETCH_DIR) if f.endswith('.mp4')]
        except OSError:
            return
        fs.sort(reverse=True)
        total = 0
        now = time.time()
        for mt, sz, p in fs:
            total += sz
            if total > max_bytes or now - mt > max_age:
                try:
                    os.remove(p)
                except OSError:
                    pass


# ====================================================================== 视频库 / 队列 / 上传

class Hub:
    """服务器和界面共享的状态。界面线程调用 set_clips / enqueue，服务器线程读。回调由界面挂上。"""

    def __init__(self):
        self.lock = threading.Lock()
        self.clips = {}           # id -> dict
        self.order = []
        self.paths = {}           # id -> path
        self.posters = {}         # id -> poster src
        self.token = ''
        self.recv_dir = ''
        self.pc_name = socket.gethostname()
        self.version = ''
        self.thumb_fn = None      # (poster_src) -> jpg 路径或 None
        self.on_event = None      # (kind, dict) -> None，界面用来刷新记录
        self.stretcher = Stretcher()
        self.queue = self._load_queue()
        self.uploads = {}
        self.stats = deque(maxlen=60)     # 最近的发送记录（给维护助手看速度）
        self.direct_urls = []             # 手机可以直连的地址（局域网 / IPv6），由界面定时刷新

    def add_stat(self, **kw):
        kw['ts'] = int(time.time())
        with self.lock:
            self.stats.append(kw)

    def recent_stats(self, n=20):
        with self.lock:
            return list(self.stats)[-n:]

    # ---- 视频
    def set_clips(self, clips):
        d, order, paths, posters = {}, [], {}, {}
        for c in clips:
            i = clip_id(c.path)
            d[i] = {'id': i, 'name': os.path.basename(c.path), 'kills': c.kills, 'type': c.type_name,
                    'category': c.category, 'agent': c.agent, 'map': c.map, 'mode': c.mode, 'kda': c.kda,
                    'score': c.score, 'won': c.won, 'time': c.time_ms, 'date': c.date_str,
                    'duration': c.duration_s, 'size': c.size, 'resolution': c.resolution, 'match': c.match_id}
            order.append(i)
            paths[i] = c.path
            posters[i] = c.poster
        with self.lock:
            self.clips, self.order, self.paths, self.posters = d, order, paths, posters

    def clip_list(self):
        with self.lock:
            return [self.clips[i] for i in self.order]

    def path_of(self, cid):
        with self.lock:
            return self.paths.get(cid)

    def emit(self, kind, **kw):
        cb = self.on_event
        if cb:
            try:
                cb(kind, kw)
            except Exception as ex:
                log('warning', '互传事件回调出错：%s', ex)

    # ---- 发到手机
    @staticmethod
    def _load_queue():
        try:
            with open(QUEUE_PATH, 'r', encoding='utf-8') as f:
                q = json.load(f)
            return [x for x in q if isinstance(x, dict) and x.get('qid')]
        except Exception:
            return []

    def _save_queue(self):
        try:
            os.makedirs(LOCAL, exist_ok=True)
            tmp = QUEUE_PATH + '.tmp'
            with open(tmp, 'w', encoding='utf-8') as f:
                json.dump(self.queue, f, ensure_ascii=False)
            os.replace(tmp, QUEUE_PATH)
        except Exception:
            pass

    def enqueue(self, clip, variant):
        cid = clip_id(clip.path)
        item = {'qid': secrets.token_hex(6), 'id': cid, 'variant': variant, 'name': os.path.basename(clip.path),
                'title': clip.type_name, 'agent': clip.agent, 'map': clip.map, 'ts': int(time.time()),
                'state': 'wait'}
        with self.lock:
            # 同一个视频同一版本还没领取的，不重复加
            for x in self.queue:
                if x['id'] == cid and x['variant'] == variant and x['state'] == 'wait':
                    return x
            self.queue.append(item)
            self.queue = self.queue[-200:]
            self._save_queue()
        if variant == 'stretch':
            self.stretcher.ensure(clip.path, clip.duration_s)
        return item

    def queue_items(self, pending_only=True):
        with self.lock:
            return [dict(x) for x in self.queue if not pending_only or x['state'] == 'wait']

    def queue_done(self, qid):
        with self.lock:
            for x in self.queue:
                if x['qid'] == qid:
                    x['state'] = 'done'
                    x['done_ts'] = int(time.time())
                    self._save_queue()
                    return x
        return None

    def queue_remove(self, qid):
        with self.lock:
            self.queue = [x for x in self.queue if x['qid'] != qid]
            self._save_queue()

    # ---- 手机传来
    def upload_init(self, name, size):
        name = safe_name(name)
        size = int(size)
        uid = hashlib.md5(('%s|%d|%s' % (name, size, self.token)).encode('utf-8')).hexdigest()[:20]
        os.makedirs(UP_TMP, exist_ok=True)
        part = os.path.join(UP_TMP, uid + '.part')
        off = os.path.getsize(part) if os.path.isfile(part) else 0
        if off > size:
            os.remove(part)
            off = 0
        with self.lock:
            self.uploads[uid] = {'name': name, 'size': size, 'part': part}
        return uid, off

    def upload_info(self, uid):
        with self.lock:
            u = self.uploads.get(uid)
        return u

    def upload_finish(self, uid):
        u = self.upload_info(uid)
        if not u:
            raise KeyError('upload')
        got = os.path.getsize(u['part']) if os.path.isfile(u['part']) else 0
        if got != u['size']:
            raise ValueError('大小不对：%d / %d' % (got, u['size']))
        folder = self.recv_dir or os.path.join(os.path.expanduser('~'), 'Downloads', '手机传来的')
        os.makedirs(folder, exist_ok=True)
        dst = unique_path(folder, u['name'])
        shutil.move(u['part'], dst)
        with self.lock:
            self.uploads.pop(uid, None)
        log('info', '收到手机文件：%s（%d 字节）', dst, got)
        self.emit('received', path=dst, size=got)
        return dst


# ====================================================================== HTTP 服务

def route_of(headers, ip):
    if headers.get('CF-Connecting-IP'):
        return '外网'
    ip = (ip or '').replace('::ffff:', '')
    if ':' in ip and ip[:1] in '23':
        return 'IPv6直连'
    return '局域网'


class Handler(BaseHTTPRequestHandler):
    server_version = 'ValMoments'
    protocol_version = 'HTTP/1.1'
    hub = None   # 由 Server 设置

    def log_message(self, fmt, *a):
        pass

    # ---- 工具
    def _json(self, obj, code=200):
        b = json.dumps(obj, ensure_ascii=False).encode('utf-8')
        self.send_response(code)
        self.send_header('Content-Type', 'application/json; charset=utf-8')
        self.send_header('Content-Length', str(len(b)))
        self.send_header('Cache-Control', 'no-store')
        self.end_headers()
        if self.command != 'HEAD':
            self.wfile.write(b)

    def _err(self, code, msg):
        self._json({'error': msg}, code)

    def _authed(self):
        tok = self.headers.get('X-VM-Token') or ''
        if not tok:
            a = self.headers.get('Authorization') or ''
            if a.lower().startswith('bearer '):
                tok = a[7:].strip()
        if not tok:
            q = urllib.parse.parse_qs(urllib.parse.urlsplit(self.path).query)
            tok = (q.get('t') or [''])[0]
        good = self.hub.token
        return bool(good) and hmac.compare_digest(tok.encode(), good.encode())

    def _route(self):
        u = urllib.parse.urlsplit(self.path)
        return u.path.rstrip('/') or '/', urllib.parse.parse_qs(u.query)

    def _send_file(self, path, name, ctype=None):
        try:
            size = os.path.getsize(path)
        except OSError:
            return self._err(404, '文件不存在')
        start, end = 0, size - 1
        rng = self.headers.get('Range')
        code = 200
        if rng:
            m = re.match(r'bytes=(\d*)-(\d*)', rng)
            if m:
                if m.group(1):
                    start = int(m.group(1))
                    if m.group(2):
                        end = min(int(m.group(2)), size - 1)
                elif m.group(2):
                    start = max(0, size - int(m.group(2)))
                if start > end or start >= size:
                    self.send_response(416)
                    self.send_header('Content-Range', 'bytes */%d' % size)
                    self.send_header('Content-Length', '0')
                    self.end_headers()
                    return
                code = 206
        self.send_response(code)
        self.send_header('Content-Type', ctype or ('video/mp4' if name.lower().endswith('.mp4') else 'application/octet-stream'))
        self.send_header('Accept-Ranges', 'bytes')
        self.send_header('Content-Length', str(end - start + 1))
        if code == 206:
            self.send_header('Content-Range', 'bytes %d-%d/%d' % (start, end, size))
        self.send_header('Content-Disposition', "attachment; filename*=UTF-8''" + urllib.parse.quote(name))
        self.send_header('Cache-Control', 'no-store')
        self.end_headers()
        if self.command == 'HEAD':
            return
        want = end - start + 1
        left = want
        who = self.headers.get('CF-Connecting-IP') or self.client_address[0]
        via = route_of(self.headers, self.client_address[0])
        t0 = time.time()
        err = ''
        try:
            with open(path, 'rb') as f:
                f.seek(start)
                while left > 0:
                    buf = f.read(min(512 * 1024, left))
                    if not buf:
                        break
                    self.wfile.write(buf)
                    left -= len(buf)
        except (ConnectionError, OSError) as ex:
            err = str(ex)
        sent = want - left
        dt = max(0.001, time.time() - t0)
        if want >= 1024 * 1024 or err:
            self.hub.add_stat(name=name, via=via, bytes=sent, secs=round(dt, 2), mbps=round(sent / 1e6 / dt, 2),
                              start=start, error=err[:120])
        # 手机是 4 条连接、每段 4MB 并发下载：每 64MB 记一行，出错必记，避免日志刷屏
        if err or want >= 16 * 1024 * 1024 or (want >= 1024 * 1024 and start % (64 * 1024 * 1024) < want):
            log('info' if not err else 'warning', '发到手机[%s %s]：%s 区间 %d-%d，发出 %.1f MB / %.1f MB，%.1f 秒，%.2f MB/s%s',
                via, who, name, start, end, sent / 1e6, want / 1e6, dt, sent / 1e6 / dt,
                ('，中断：' + err) if err else '')

    # ---- GET
    def do_HEAD(self):
        self.do_GET()

    def do_GET(self):
        path, q = self._route()
        if path == '/api/ping':
            return self._json({'ok': True, 'app': 'ValMoments'})
        if path in ('/app', '/app/ValMoments.apk'):
            apk = apk_path()
            if not apk:
                return self._err(404, '安装包里没有手机 App')
            return self._send_file(apk, 'ValMoments_Phone_%s.apk' % (apk_version() or ''),
                                   'application/vnd.android.package-archive')
        if not self._authed():
            return self._err(401, '未配对或配对已失效')
        h = self.hub
        if path == '/api/info':
            return self._json({'name': h.pc_name, 'version': h.version, 'appVersion': apk_version(), 'clips': len(h.order),
                               'ffmpeg': bool(ffmpeg_path()), 'maxChunk': MAX_CHUNK, 'direct': list(h.direct_urls),
                               'stretchMode': h.stretcher.mode})
        if path == '/api/clips':
            return self._json({'clips': h.clip_list()})
        if path == '/api/queue':
            return self._json({'items': h.queue_items()})
        m = re.match(r'^/api/(thumb|prepare|file)/([0-9a-f]{16})$', path)
        if not m:
            return self._err(404, '没有这个接口')
        kind, cid = m.groups()
        src = h.path_of(cid)
        if not src or not os.path.isfile(src):
            return self._err(404, '视频不存在')
        variant = (q.get('v') or ['orig'])[0]
        if kind == 'thumb':
            fn = h.thumb_fn
            jpg = fn(h.posters.get(cid) or '') if fn else None
            if not jpg or not os.path.isfile(jpg):
                return self._err(404, '没有封面')
            data = open(jpg, 'rb').read()
            self.send_response(200)
            self.send_header('Content-Type', 'image/jpeg')
            self.send_header('Content-Length', str(len(data)))
            self.send_header('Cache-Control', 'max-age=86400')
            self.end_headers()
            if self.command != 'HEAD':
                self.wfile.write(data)
            return
        if kind == 'prepare':
            if variant != 'stretch':
                return self._json({'state': 'ready', 'progress': 1.0, 'size': os.path.getsize(src)})
            dur = (h.clips.get(cid) or {}).get('duration') or 0
            return self._json(h.stretcher.ensure(src, dur))
        # file
        base = os.path.splitext(os.path.basename(src))[0]
        if variant == 'stretch':
            st = h.stretcher.status(src)
            if st['state'] != 'ready':
                return self._json(st, 409)
            if self._first_range():
                h.emit('sent', id=cid, variant=variant)
            return self._send_file(h.stretcher.out_path(src), base + '_16x9.mp4')
        if self._first_range():
            h.emit('sent', id=cid, variant=variant)
        return self._send_file(src, os.path.basename(src))

    def _first_range(self):
        r = self.headers.get('Range') or ''
        return self.command == 'GET' and (not r or r.startswith('bytes=0-'))

    # ---- POST / PUT
    def _body(self, limit=1 << 20):
        n = int(self.headers.get('Content-Length') or 0)
        if n > limit:
            raise ValueError('太大')
        return self.rfile.read(n) if n else b''

    def do_POST(self):
        path, q = self._route()
        if not self._authed():
            return self._err(401, '未配对或配对已失效')
        h = self.hub
        try:
            m = re.match(r'^/api/queue/([0-9a-f]+)/done$', path)
            if m:
                x = h.queue_done(m.group(1))
                if x:
                    h.emit('queue_done', item=x)
                return self._json({'ok': bool(x)})
            if path == '/api/upload/init':
                d = json.loads(self._body() or b'{}')
                uid, off = h.upload_init(d.get('name'), d.get('size', 0))
                h.emit('upload_start', uid=uid, name=safe_name(d.get('name')), size=int(d.get('size', 0)))
                return self._json({'uid': uid, 'offset': off, 'maxChunk': MAX_CHUNK})
            m = re.match(r'^/api/upload/([0-9a-f]{20})/finish$', path)
            if m:
                self._body()
                dst = h.upload_finish(m.group(1))
                return self._json({'ok': True, 'path': dst})
        except KeyError:
            return self._err(404, '上传不存在，请重新开始')
        except ValueError as ex:
            return self._err(400, str(ex))
        except Exception as ex:
            log('warning', '互传接口出错 %s：%s', path, ex)
            return self._err(500, str(ex))
        return self._err(404, '没有这个接口')

    def do_PUT(self):
        path, q = self._route()
        if not self._authed():
            return self._err(401, '未配对或配对已失效')
        m = re.match(r'^/api/upload/([0-9a-f]{20})$', path)
        if not m:
            return self._err(404, '没有这个接口')
        h = self.hub
        u = h.upload_info(m.group(1))
        if not u:
            return self._err(404, '上传不存在，请重新开始')
        n = int(self.headers.get('Content-Length') or 0)
        off = int((q.get('offset') or ['0'])[0])
        have = os.path.getsize(u['part']) if os.path.isfile(u['part']) else 0
        if off != have:
            return self._json({'error': '位置不对', 'offset': have}, 409)
        if n <= 0 or n > MAX_CHUNK or have + n > u['size']:
            return self._err(400, '分片大小不对')
        left = n
        with open(u['part'], 'ab') as f:
            while left > 0:
                buf = self.rfile.read(min(1024 * 1024, left))
                if not buf:
                    break
                f.write(buf)
                left -= len(buf)
        have = os.path.getsize(u['part'])
        h.emit('upload_progress', uid=m.group(1), name=u['name'], got=have, size=u['size'])
        return self._json({'offset': have})


class _DualStackServer(ThreadingHTTPServer):
    address_family = socket.AF_INET6

    def server_bind(self):
        try:
            self.socket.setsockopt(socket.IPPROTO_IPV6, socket.IPV6_V6ONLY, 0)
        except (OSError, AttributeError):
            pass
        try:
            self.socket.setsockopt(socket.SOL_SOCKET, socket.SO_SNDBUF, 4 * 1024 * 1024)
        except OSError:
            pass
        super().server_bind()


class Server:
    def __init__(self, hub, port=DEFAULT_PORT):
        self.hub = hub
        self.port = port
        self.httpd = None
        self.thread = None

    def start(self):
        if self.httpd:
            return True
        handler = type('H', (Handler,), {'hub': self.hub})
        last = None
        for port in (self.port, self.port + 1, self.port + 2, 0):
            try:
                try:
                    self.httpd = _DualStackServer(('::', port), handler)   # IPv4 + IPv6 一起听
                except OSError:
                    self.httpd = ThreadingHTTPServer(('0.0.0.0', port), handler)
                self.httpd.daemon_threads = True
                self.port = self.httpd.server_address[1]
                break
            except OSError as ex:
                last = ex
        if not self.httpd:
            log('warning', '互传服务启动失败：%s', last)
            return False
        self.thread = threading.Thread(target=self.httpd.serve_forever, daemon=True)
        self.thread.start()
        log('info', '互传服务已启动：端口 %d', self.port)
        return True

    def stop(self):
        if self.httpd:
            self.httpd.shutdown()
            self.httpd.server_close()
            self.httpd = None


# ====================================================================== Cloudflare 隧道

class Tunnel:
    """管理 cloudflared：下载、授权、建隧道、绑域名、后台运行并自动重连。"""

    def __init__(self):
        self.exe = os.path.join(BIN_DIR, 'cloudflared.exe')
        self.cert = os.path.join(CF_DIR, 'cert.pem')
        self.cred = os.path.join(CF_DIR, 'tunnel.json')
        self.conf = os.path.join(CF_DIR, 'config.yml')
        self.proc = None
        self.state = 'off'          # off / starting / connected / error
        self.detail = ''
        self._stop = threading.Event()
        self._thr = None
        self.on_state = None

    def _set(self, state, detail=''):
        self.state, self.detail = state, detail
        cb = self.on_state
        if cb:
            try:
                cb(state, detail)
            except Exception:
                pass

    # ---- 准备
    def installed(self):
        return os.path.isfile(self.exe) and os.path.getsize(self.exe) > 1_000_000

    def authorized(self):
        return os.path.isfile(self.cert)

    def tunnel_id(self):
        try:
            with open(self.cred, 'r', encoding='utf-8') as f:
                return json.load(f).get('TunnelID') or ''
        except Exception:
            return ''

    def download(self, progress=None, url=CLOUDFLARED_URL):
        os.makedirs(BIN_DIR, exist_ok=True)
        tmp = self.exe + '.part'
        req = urllib.request.Request(url, headers={'User-Agent': 'ValMoments'})
        with urllib.request.urlopen(req, timeout=60) as r, open(tmp, 'wb') as f:
            total = int(r.headers.get('Content-Length') or 0)
            got = 0
            while True:
                b = r.read(256 * 1024)
                if not b:
                    break
                f.write(b)
                got += len(b)
                if progress:
                    progress(got, total)
        if os.path.getsize(tmp) < 1_000_000:
            raise RuntimeError('下载的文件不完整')
        os.replace(tmp, self.exe)
        log('info', '已下载 cloudflared（%d 字节）', os.path.getsize(self.exe))

    def use_local_exe(self, src):
        os.makedirs(BIN_DIR, exist_ok=True)
        shutil.copyfile(src, self.exe)

    def _run(self, args, timeout=120):
        r = subprocess.run([self.exe] + args, capture_output=True, text=True, encoding='utf-8',
                           errors='ignore', timeout=timeout, creationflags=NO_WIN)
        out = (r.stdout or '') + (r.stderr or '')
        log('info', 'cloudflared %s → %d：%s', ' '.join(a for a in args if 'cert' not in a)[:120], r.returncode,
            out.strip()[-300:])
        return r.returncode, out

    def login(self, timeout=600, on_url=None):
        """打开浏览器让用户选域名授权；cert.pem 出现就算成功。"""
        os.makedirs(CF_DIR, exist_ok=True)
        default_cert = os.path.join(os.path.expanduser('~'), '.cloudflared', 'cert.pem')
        before = os.path.getmtime(default_cert) if os.path.isfile(default_cert) else 0
        p = subprocess.Popen([self.exe, 'tunnel', 'login'], stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                             text=True, encoding='utf-8', errors='ignore', creationflags=NO_WIN)
        url = {'u': ''}

        def reader():
            for line in p.stdout:
                m = re.search(r'https://dash\.cloudflare\.com/argotunnel\S+', line)
                if m and not url['u']:
                    url['u'] = m.group(0)
                    if on_url:
                        on_url(url['u'])
        threading.Thread(target=reader, daemon=True).start()
        t0 = time.time()
        while time.time() - t0 < timeout:
            if os.path.isfile(default_cert) and os.path.getmtime(default_cert) > before:
                time.sleep(1)
                shutil.copyfile(default_cert, self.cert)
                try:
                    p.terminate()
                except Exception:
                    pass
                log('info', 'Cloudflare 授权成功')
                return url['u']
            if p.poll() is not None and not os.path.isfile(self.cert):
                if os.path.isfile(default_cert) and os.path.getmtime(default_cert) > before:
                    continue
                break
            time.sleep(1)
        try:
            p.terminate()
        except Exception:
            pass
        raise RuntimeError('没有完成授权（浏览器里需要选择你的域名并点「授权」）')

    def setup(self, hostname):
        """建隧道（已有就复用）并把 hostname 指过来。"""
        hostname = hostname.strip().lower().strip('/')
        hostname = re.sub(r'^https?://', '', hostname)
        if not re.match(r'^[a-z0-9.-]+\.[a-z]{2,}$', hostname):
            raise ValueError('域名格式不对，例如 vm.example.com')
        tid = self.tunnel_id()
        if not tid:
            name = 'valmoments-' + secrets.token_hex(3)
            code, out = self._run(['--origincert', self.cert, 'tunnel', 'create', '--credentials-file', self.cred, name])
            tid = self.tunnel_id()
            if code != 0 or not tid:
                raise RuntimeError('建隧道失败：' + out.strip()[-200:])
        code, out = self._run(['--origincert', self.cert, 'tunnel', 'route', 'dns', '--overwrite-dns', tid, hostname])
        if code != 0:
            raise RuntimeError('绑定域名失败：' + out.strip()[-200:])
        return tid

    def write_config(self, hostname, port):
        tid = self.tunnel_id()
        # 国内 UDP（QUIC）经常被限速，固定用 http2（TCP）
        txt = ('tunnel: %s\ncredentials-file: %s\nno-autoupdate: true\nprotocol: http2\n'
               'ingress:\n  - hostname: %s\n    service: http://127.0.0.1:%d\n  - service: http_status:404\n'
               % (tid, json.dumps(self.cred), hostname, port))
        os.makedirs(CF_DIR, exist_ok=True)
        with open(self.conf, 'w', encoding='utf-8') as f:
            f.write(txt)

    # ---- 运行
    def start(self, hostname, port):
        self.stop()
        if not (self.installed() and self.tunnel_id()):
            self._set('error', '还没设置好')
            return
        self.write_config(hostname, port)
        self._stop.clear()
        self._thr = threading.Thread(target=self._loop, daemon=True)
        self._thr.start()

    def _loop(self):
        backoff = 3
        while not self._stop.is_set():
            self._set('starting', '正在连接 Cloudflare…')
            try:
                self.proc = subprocess.Popen([self.exe, 'tunnel', '--config', self.conf, '--no-autoupdate',
                                              '--loglevel', 'info', 'run'],
                                             stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
                                             encoding='utf-8', errors='ignore', creationflags=NO_WIN)
            except Exception as ex:
                self._set('error', '启动失败：%s' % ex)
                return
            conns = 0
            tail = []
            for line in self.proc.stdout:
                tail = (tail + [line.strip()])[-8:]
                if 'Registered tunnel connection' in line:
                    conns += 1
                    self._set('connected', '已连接（%d 条线路）' % conns)
                    backoff = 3
                elif 'Unregistered tunnel connection' in line or 'Connection terminated' in line:
                    conns = max(0, conns - 1)
                    if conns == 0:
                        self._set('starting', '线路断开，正在重连…')
                if self._stop.is_set():
                    break
            self.proc.wait()
            if self._stop.is_set():
                break
            log('warning', 'cloudflared 退出（%s）：%s', self.proc.returncode, ' | '.join(tail)[-300:])
            self._set('error', '隧道断了，%d 秒后重连' % backoff)
            if self._stop.wait(backoff):
                break
            backoff = min(backoff * 2, 60)
        self._set('off', '')

    def stop(self):
        self._stop.set()
        p = self.proc
        if p and p.poll() is None:
            try:
                p.terminate()
                p.wait(5)
            except Exception:
                try:
                    p.kill()
                except Exception:
                    pass
        self.proc = None

    def reset(self):
        self.stop()
        for f in (self.cred, self.conf):
            try:
                os.remove(f)
            except OSError:
                pass
