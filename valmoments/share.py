# -*- coding: utf-8 -*-
"""生成下载链接：压缩到 100MB 以内 → 上传蓝奏云 → 取分享链接 → 删除本地压缩文件。

蓝奏云没有官方接口，这里的做法参考开源项目 zaxtyson/LanZouCloud-API（MIT）：
登录拿到 Cookie（phpdisk_info / ylogin），上传 pc.woozooo.com/fileup.php，
doupload.php task=22 取分享链接。蓝奏改版后可能要跟着改。
"""
import base64
import json
import math
import os
import queue
import re
import shutil
import subprocess
import sys
import threading
import time
import zipfile

from PySide6.QtCore import QObject, Signal

try:
    from . import applog, data
except ImportError:
    import applog, data

LIMIT_BYTES = 95_000_000          # 目标大小（蓝奏免费单文件 100MB，留余量）
HARD_LIMIT = 99_000_000           # 超过这个就降码率重压
AUDIO_KBPS = 128
SEG_SECONDS = 300                 # 超长视频每段 5 分钟

LOCAL_DIR = os.path.join(os.environ.get('LOCALAPPDATA') or os.path.expanduser('~'), 'ValMomentsManager')
TMP_DIR = os.path.join(LOCAL_DIR, 'share_tmp')

_NOWIN = 0x08000000 if sys.platform.startswith('win') else 0   # CREATE_NO_WINDOW


# =================================================================== ffmpeg
def ffmpeg_path():
    names = ['ffmpeg.exe', 'ffmpeg'] if sys.platform.startswith('win') else ['ffmpeg']
    base = os.path.dirname(os.path.abspath(sys.executable if getattr(sys, 'frozen', False) else __file__))
    cands = [os.path.join(base, 'ffmpeg'), base, os.path.join(os.path.dirname(base), 'ffmpeg')]
    for d in cands:
        for n in names:
            p = os.path.join(d, n)
            if os.path.isfile(p):
                return p
    return shutil.which('ffmpeg')


def _run(args, timeout=30):
    return subprocess.run(args, stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=timeout,
                          creationflags=_NOWIN)


_ENCODER = {'name': None}


def detect_encoder(ff=None):
    """按 NVIDIA → Intel → AMD 试一下硬件编码，都不行用 CPU（libx264）。结果缓存。"""
    if _ENCODER['name']:
        return _ENCODER['name']
    ff = ff or ffmpeg_path()
    found = 'libx264'
    if ff:
        for enc in ('h264_nvenc', 'h264_qsv', 'h264_amf'):
            try:
                r = _run([ff, '-hide_banner', '-v', 'error', '-f', 'lavfi', '-i', 'color=c=black:s=640x360:r=30:d=0.5',
                          '-c:v', enc, '-f', 'null', '-'], timeout=20)
                if r.returncode == 0:
                    found = enc
                    break
            except Exception:
                pass
    _ENCODER['name'] = found
    applog.log.info('分享：编码器 %s（ffmpeg=%s）', found, ff)
    return found


ENC_LABEL = {'h264_nvenc': 'NVIDIA 显卡', 'h264_qsv': 'Intel 核显', 'h264_amf': 'AMD 显卡', 'libx264': 'CPU'}


def probe(ff, path):
    """用 ffmpeg -i 读时长、宽高、帧率（不依赖 ffprobe）。"""
    try:
        r = _run([ff, '-hide_banner', '-i', path], timeout=20)
        t = r.stderr.decode('utf-8', 'replace')
    except Exception:
        return {}
    info = {}
    m = re.search(r'Duration:\s*(\d+):(\d+):(\d+(?:\.\d+)?)', t)
    if m:
        info['dur'] = int(m.group(1)) * 3600 + int(m.group(2)) * 60 + float(m.group(3))
    m = re.search(r'Video:.*?(\d{3,5})x(\d{3,5})', t)
    if m:
        info['w'], info['h'] = int(m.group(1)), int(m.group(2))
    m = re.search(r'(\d+(?:\.\d+)?)\s*fps', t)
    if m:
        info['fps'] = float(m.group(1))
    return info


def plan_for(dur, src_size, src_h=1080, src_fps=60):
    """按时长分档。返回 dict(mode=direct/encode, parts=[(start, len)], height, fps, vkbps, label)。"""
    dur = max(1.0, float(dur or 0))
    if src_size and src_size <= LIMIT_BYTES:
        return {'mode': 'direct', 'parts': [(0, dur)], 'label': '不用压缩'}
    parts = [(0, dur)]
    seg = dur
    if dur > 570:
        n = int(math.ceil(dur / SEG_SECONDS))
        seg = dur / n
        parts = [(i * seg, seg if i < n - 1 else dur - i * seg) for i in range(n)]
    vk = int(LIMIT_BYTES * 8 / seg / 1000 - AUDIO_KBPS)
    src_h = src_h or 1080
    src_fps = src_fps or 60
    if vk >= 4500:
        h, fps, lab = src_h, src_fps, '原画质'
    elif vk >= 3000:
        h, fps, lab = min(src_h, 900), src_fps, '900p'
    elif vk >= 2000:
        h, fps, lab = min(src_h, 720), src_fps, '720p'
    else:
        h, fps, lab = min(src_h, 720), min(src_fps, 30), '720p 30帧'
    if len(parts) > 1:
        lab = '切成 %d 段 · 720p' % len(parts)
        h, fps = min(src_h, 720), src_fps
    # 源本身码率比目标低就别抬码率
    if src_size and dur:
        src_vk = int(src_size * 8 / dur / 1000 - AUDIO_KBPS)
        vk = max(300, min(vk, src_vk))
    return {'mode': 'encode', 'parts': parts, 'height': h, 'fps': fps, 'vkbps': vk, 'label': lab}


def plan_text(c):
    p = plan_for(c.duration_s, c.size)
    return p['label']


def _enc_args(enc, vk):
    v, mx, buf = '%dk' % vk, '%dk' % int(vk * 1.5), '%dk' % int(vk * 2)
    if enc == 'h264_nvenc':
        return ['-c:v', enc, '-preset', 'p4', '-rc', 'vbr', '-b:v', v, '-maxrate', mx, '-bufsize', buf]
    if enc == 'h264_qsv':
        return ['-c:v', enc, '-preset', 'faster', '-b:v', v, '-maxrate', mx, '-bufsize', buf]
    if enc == 'h264_amf':
        return ['-c:v', enc, '-quality', 'speed', '-rc', 'vbr_peak', '-b:v', v, '-maxrate', mx, '-bufsize', buf]
    return ['-c:v', 'libx264', '-preset', 'superfast', '-b:v', v, '-maxrate', mx, '-bufsize', buf]


class Cancelled(Exception):
    pass


def encode_part(ff, enc, src, dst, start, length, height, fps, vk, src_h, src_fps, progress, cancel, procs,
                trim=True):
    vf = []
    if height and src_h and height < src_h:
        vf.append('scale=-2:%d' % height)
    args = [ff, '-hide_banner', '-v', 'error', '-y', '-nostats', '-progress', 'pipe:1']
    if enc != 'libx264':
        args += ['-hwaccel', 'auto']
    if start > 0.01:
        args += ['-ss', '%.3f' % start]
    args += ['-i', src]
    if trim and length and length > 0:
        args += ['-t', '%.3f' % length]
    if vf:
        args += ['-vf', ','.join(vf)]
    if fps and src_fps and fps < src_fps - 1:
        args += ['-r', str(int(fps))]
    args += _enc_args(enc, vk) + ['-pix_fmt', 'yuv420p', '-c:a', 'aac', '-b:a', '%dk' % AUDIO_KBPS,
                                 '-movflags', '+faststart', dst]
    t0 = time.time()
    p = subprocess.Popen(args, stdout=subprocess.PIPE, stderr=subprocess.PIPE, creationflags=_NOWIN)
    procs.append(p)
    err = []
    th = threading.Thread(target=lambda: err.append(p.stderr.read()), daemon=True)
    th.start()
    try:
        for line in p.stdout:
            if cancel():
                p.kill()
                raise Cancelled()
            line = line.decode('ascii', 'ignore').strip()
            if line.startswith('out_time_us=') or line.startswith('out_time_ms='):
                try:
                    us = int(line.split('=', 1)[1])
                    progress(min(1.0, us / 1e6 / max(0.1, length)))
                except ValueError:
                    pass
        p.wait()
    finally:
        if p in procs:
            procs.remove(p)
    th.join(2)
    if cancel():
        raise Cancelled()
    if p.returncode != 0:
        msg = (err[0] if err else b'').decode('utf-8', 'replace').strip()[-400:]
        raise RuntimeError('ffmpeg 出错（%s）：%s' % (enc, msg or p.returncode))
    applog.log.info('分享：压缩 %s 用 %s，%.1f 秒，%d 字节', os.path.basename(src), enc, time.time() - t0,
                    os.path.getsize(dst))


def out_duration(ff, path):
    return probe(ff, path).get('dur', 0)


# =================================================================== 凭据（Windows DPAPI）
def protect(text):
    if not text:
        return ''
    raw = text.encode('utf-8')
    if sys.platform.startswith('win'):
        try:
            import ctypes
            from ctypes import wintypes

            class BLOB(ctypes.Structure):
                _fields_ = [('cbData', wintypes.DWORD), ('pbData', ctypes.POINTER(ctypes.c_char))]
            buf = ctypes.create_string_buffer(raw, len(raw))
            bi = BLOB(len(raw), ctypes.cast(buf, ctypes.POINTER(ctypes.c_char)))
            bo = BLOB()
            if ctypes.windll.crypt32.CryptProtectData(ctypes.byref(bi), None, None, None, None, 0x1, ctypes.byref(bo)):
                out = ctypes.string_at(bo.pbData, bo.cbData)
                ctypes.windll.kernel32.LocalFree(bo.pbData)
                return 'dpapi:' + base64.b64encode(out).decode()
        except Exception:
            applog.log.exception('DPAPI 加密失败')
    return 'b64:' + base64.b64encode(raw).decode()


def unprotect(s):
    if not s:
        return ''
    try:
        kind, b = s.split(':', 1)
        raw = base64.b64decode(b)
        if kind == 'b64':
            return raw.decode('utf-8')
        import ctypes
        from ctypes import wintypes

        class BLOB(ctypes.Structure):
            _fields_ = [('cbData', wintypes.DWORD), ('pbData', ctypes.POINTER(ctypes.c_char))]
        buf = ctypes.create_string_buffer(raw, len(raw))
        bi = BLOB(len(raw), ctypes.cast(buf, ctypes.POINTER(ctypes.c_char)))
        bo = BLOB()
        if ctypes.windll.crypt32.CryptUnprotectData(ctypes.byref(bi), None, None, None, None, 0x1, ctypes.byref(bo)):
            out = ctypes.string_at(bo.pbData, bo.cbData)
            ctypes.windll.kernel32.LocalFree(bo.pbData)
            return out.decode('utf-8')
    except Exception:
        applog.log.exception('凭据解密失败')
    return ''


# =================================================================== 蓝奏云
class LanzouError(Exception):
    pass


class NeedLogin(LanzouError):
    pass


def _acw(html_text):
    """蓝奏的反爬：页面给 arg1，算出 acw_sc__v2 Cookie 再请求一次。"""
    m = re.search(r"arg1='([0-9A-Z]+)'", html_text)
    if not m:
        return ''
    arg1 = m.group(1)
    v1 = [15, 35, 29, 24, 33, 16, 1, 38, 10, 9, 19, 31, 40, 27, 22, 23, 25, 13, 6, 11, 39, 18, 20, 8, 14, 21, 32, 26, 2,
          30, 7, 4, 17, 5, 3, 28, 34, 37, 12, 36]
    v2 = [''] * len(v1)
    for i, ch in enumerate(arg1):
        for j, v in enumerate(v1):
            if v == i + 1:
                v2[j] = ch
    s = ''.join(v2)
    key = '3000176000856006061501533003690027800375'
    out = ''
    for i in range(0, min(len(s), len(key)), 2):
        out += format(int(s[i:i + 2], 16) ^ int(key[i:i + 2], 16), '02x')
    return out


class Lanzou:
    PC = 'https://pc.woozooo.com'
    UA = ('Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) '
          'Chrome/120.0 Safari/537.36')
    UA_PHONE = ('Mozilla/5.0 (Linux; Android 10; SM-G9750) AppleWebKit/537.36 (KHTML, like Gecko) '
                'Chrome/120.0 Mobile Safari/537.36')

    def __init__(self):
        import requests
        self.s = requests.Session()
        self.s.headers.update({'User-Agent': self.UA, 'Referer': self.PC + '/mydisk.php',
                               'Accept-Language': 'zh-CN,zh;q=0.9'})

    def _req(self, method, url, **kw):
        kw.setdefault('timeout', 20)
        r = self.s.request(method, url, **kw)
        if 'acw_sc__v2' in r.text and 'arg1=' in r.text:
            self.s.cookies.set('acw_sc__v2', _acw(r.text))
            r = self.s.request(method, url, **kw)
        return r

    # ---- 登录
    def set_cookie(self, cookie):
        """cookie: dict 或浏览器里复制的 'a=b; c=d' 字符串"""
        if isinstance(cookie, str):
            d = {}
            for kv in cookie.split(';'):
                if '=' in kv:
                    k, v = kv.split('=', 1)
                    d[k.strip()] = v.strip()
            cookie = d
        for k, v in (cookie or {}).items():
            if k and v:
                self.s.cookies.set(k, v, domain='.woozooo.com')

    def cookie_dict(self):
        return {c.name: c.value for c in self.s.cookies if c.name in ('phpdisk_info', 'ylogin') and c.value}

    def _ck(self, name):
        for c in self.s.cookies:
            if c.name == name and c.value:
                return c.value
        return ''

    def _uid(self):
        return self._ck('ylogin')

    def _dou(self, data):
        url = self.PC + '/doupload.php' + (('?uid=' + self._uid()) if self._uid() else '')
        return self._req('POST', url, data=data)

    def is_logged_in(self):
        if not self._ck('phpdisk_info'):
            return False
        try:
            r = self._dou({'task': 47, 'folder_id': -1})
            t = r.text
            ok = r.status_code == 200 and 'login not' not in t and '"zt":9' not in t.replace(' ', '')
            if not ok:
                applog.log.info('蓝奏云 Cookie 检查未通过：%s', t[:160])
            return ok
        except Exception as ex:
            applog.log.warning('蓝奏云 Cookie 检查出错：%s', ex)
            return False

    def login(self, user, pwd):
        r = self._req('GET', self.PC + '/account.php')
        m = re.search(r'name="formhash"\s+value="(.+?)"', r.text)
        form = {'task': '3', 'setSessionId': '', 'setToken': '', 'setSig': '', 'setScene': '',
                'uid': user, 'pwd': pwd}
        if m:
            form['formhash'] = m.group(1)
        r = self._req('POST', self.PC + '/mydisk.php', data=form, headers={'User-Agent': self.UA_PHONE})
        # 现在蓝奏返回的是 <script>alert("…")</script> 网页，不一定是 JSON；以拿到 phpdisk_info Cookie 为准
        if self._ck('phpdisk_info'):
            applog.log.info('蓝奏云账号密码登录成功')
            return True
        msg = ''
        try:
            msg = str(r.json().get('info', ''))
        except ValueError:
            m = re.search(r'alert\(["\'](.+?)["\']\)', r.text)
            if m:
                msg = m.group(1)
        applog.log.warning('蓝奏云登录返回（%d）：%s', r.status_code, re.sub(r'\s+', ' ', r.text)[:200])
        if 'aliyun_waf' in r.text or 'captcha' in r.text:
            raise LanzouError('需要滑块验证')
        raise LanzouError(msg or '登录失败（没拿到 Cookie）')

    # ---- 上传
    def upload(self, path, name, folder_id=-1, progress=None, cancel=None):
        from requests_toolbelt import MultipartEncoder, MultipartEncoderMonitor
        if 'phpdisk_info' not in self.s.cookies:
            raise NeedLogin('没有登录')
        size = os.path.getsize(path)
        with open(path, 'rb') as f:
            # 蓝奏网页版现在用 html5up.php（fileup.php 已 404），字段照网页上传器填
            enc = MultipartEncoder([('task', '1'), ('vie', '2'), ('ve', '2'), ('id', 'WU_FILE_0'),
                                    ('name', name), ('type', 'application/x-zip-compressed'),
                                    ('lastModifiedDate', time.strftime('%a %b %d %Y %H:%M:%S GMT+0800 (中国标准时间)')),
                                    ('size', str(size)), ('folder_id_bb_n', str(folder_id)),
                                    ('upload_file', (name, f, 'application/x-zip-compressed'))])

            def cb(mon):
                if cancel and cancel():
                    raise Cancelled()
                if progress:
                    progress(mon.bytes_read / max(1, mon.len))
            mon = MultipartEncoderMonitor(enc, cb)
            url = self.PC + '/html5up.php' + (('?uid=' + self._uid()) if self._uid() else '')
            r = self.s.post(url, data=mon, headers={'Content-Type': mon.content_type,
                                                    'Origin': self.PC, 'Referer': self.PC + '/mydisk.php'},
                            timeout=(20, 3600))
        try:
            j = r.json()
        except ValueError:
            applog.log.warning('上传返回（%d）：%s', r.status_code, re.sub(r'\s+', ' ', r.text)[:300])
            raise LanzouError('上传返回了看不懂的内容')
        if str(j.get('zt')) != '1':
            info = str(j.get('info', ''))
            applog.log.warning('上传返回：%s', str(j)[:300])
            if '登录' in info or 'login' in info:
                raise NeedLogin(info)
            raise LanzouError(info or '上传失败')
        return int(j['text'][0]['id'])

    def share_info(self, file_id):
        r = self._dou({'task': 22, 'file_id': file_id})
        try:
            info = r.json().get('info') or {}
        except ValueError:
            raise LanzouError('取分享链接返回：%s' % r.text[:120])
        if not isinstance(info, dict) or not info.get('f_id'):
            raise LanzouError('取分享链接失败')
        url = str(info.get('is_newd', '')).rstrip('/') + '/' + info['f_id']
        pwd = info.get('pwd', '') if str(info.get('onof')) == '1' else ''
        return url, pwd

    def set_pwd(self, file_id, pwd):
        r = self._dou({'task': 23, 'file_id': file_id, 'shows': 1 if pwd else 0, 'shownames': pwd})
        try:
            return str(r.json().get('zt')) == '1'
        except ValueError:
            return False


# =================================================================== 任务
def share_name(c, idx=None, n=1):
    label = data.KILL_LABELS.get(c.kills, '') if c.kills >= 3 else (c.type_name or '').replace('时刻', '')
    day = time.strftime('%Y%m%d_%H%M', time.localtime(c.time_ms / 1000)) if c.time_ms else ''
    base = '_'.join(b for b in (day, c.agent, label, c.map) if b) or os.path.splitext(os.path.basename(c.path))[0]
    base = re.sub(r'[\\/:*?"<>|$%^!()+=`\';,\s]+', '_', base).strip('_')
    if n > 1:
        base += '_第%d段' % (idx + 1)
    return base


def file_key(path):
    try:
        st = os.stat(path)
        return '%s|%d|%d' % (os.path.normcase(path), int(st.st_mtime), st.st_size)
    except OSError:
        return os.path.normcase(path)


class Task:
    def __init__(self, clip):
        self.clip = clip
        self.state = 'wait'       # wait / encode / upload / done / fail / cancel
        self.progress = 0.0
        self.detail = '等待中'
        self.links = []           # [(url, pwd)]
        self.error = ''
        self.files = []           # 压缩好、待上传的 [(path, name)]
        self.cancelled = False


class ShareManager(QObject):
    """压缩一个线程、上传一个线程：压下一个的同时传上一个。"""
    changed = Signal(object)        # Task
    finished = Signal(object)       # Task
    needLogin = Signal(str)

    def __init__(self, main):
        super().__init__()
        self.main = main
        self.tasks = []
        self._enc_q = queue.Queue()
        self._up_q = queue.Queue()
        self._procs = []
        self._lz = None
        self._lz_lock = threading.Lock()
        threading.Thread(target=self._enc_loop, daemon=True, name='share-encode').start()
        threading.Thread(target=self._up_loop, daemon=True, name='share-upload').start()
        threading.Thread(target=cleanup_tmp, daemon=True).start()

    # ---- 链接缓存
    def cached(self, c):
        rec = self.main.cfg.get('share_links', {}).get(file_key(c.path))
        return rec.get('links') if rec else None

    def shared_paths(self):
        out = set()
        for k in self.main.cfg.get('share_links', {}):
            out.add(k.split('|', 1)[0])
        return out

    def forget(self, c):
        self.main.cfg.get('share_links', {}).pop(file_key(c.path), None)

    # ---- 队列
    def add(self, clips):
        new = []
        busy = {os.path.normcase(t.clip.path) for t in self.tasks if t.state in ('wait', 'encode', 'upload')}
        for c in clips:
            if os.path.normcase(c.path) in busy:
                continue
            t = Task(c)
            self.tasks.append(t)
            new.append(t)
            self._enc_q.put(t)
        return new

    def retry(self, t):
        if t.state not in ('fail', 'cancel'):
            return
        t.state, t.error, t.cancelled, t.progress = 'wait', '', False, 0.0
        t.detail = '等待中'
        if t.files and all(os.path.isfile(p) for p, _ in t.files):
            self._up_q.put(t)        # 压缩好的还在，直接重传
        else:
            t.files = []
            self._enc_q.put(t)
        self.changed.emit(t)

    def cancel(self, t):
        t.cancelled = True
        if t.state == 'wait':
            t.state, t.detail = 'cancel', '已取消'
            self._cleanup(t)
            self.changed.emit(t)
        for p in list(self._procs):
            try:
                p.kill()
            except Exception:
                pass

    def clear_finished(self):
        self.tasks = [t for t in self.tasks if t.state in ('wait', 'encode', 'upload')]

    def busy(self):
        return any(t.state in ('wait', 'encode', 'upload') for t in self.tasks)

    def _set(self, t, state=None, progress=None, detail=None):
        if state is not None:
            t.state = state
        if progress is not None:
            t.progress = progress
        if detail is not None:
            t.detail = detail
        self.changed.emit(t)

    def _fail(self, t, msg):
        if t.cancelled:
            t.state, t.detail = 'cancel', '已取消'
            self._cleanup(t)
        else:
            t.state, t.error, t.detail = 'fail', msg, '失败：' + msg
            applog.log.warning('分享失败 %s：%s', t.clip.path, msg)
        self.changed.emit(t)
        self.finished.emit(t)

    def _cleanup(self, t):
        for p, _ in t.files:
            if os.path.dirname(os.path.abspath(p)).startswith(os.path.abspath(TMP_DIR)):
                try:
                    os.remove(p)
                except OSError:
                    pass
        t.files = []

    # ---- 压缩线程
    def _enc_loop(self):
        while True:
            t = self._enc_q.get()
            if t.cancelled:
                continue
            try:
                self._encode(t)
                if t.cancelled:
                    raise Cancelled()
                self._set(t, 'wait', 0.0, '等待上传')
                self._up_q.put(t)
            except Cancelled:
                self._fail(t, '已取消')
            except Exception as ex:
                applog.log.exception('压缩失败')
                self._fail(t, str(ex))

    def _encode(self, t):
        c = t.clip
        if not os.path.isfile(c.path):
            raise RuntimeError('视频文件不在了')
        ff = ffmpeg_path()
        size = os.path.getsize(c.path)
        os.makedirs(TMP_DIR, exist_ok=True)
        if size <= LIMIT_BYTES:
            name = share_name(c)
            t.files = [(c.path, name + '.zip')]
            self._set(t, 'encode', 1.0, '不用压缩')
            return self._zip_all(t)
        if not ff:
            raise RuntimeError('找不到 ffmpeg，请重新安装软件')
        self._set(t, 'encode', 0.0, '检测编码器…')
        enc = detect_encoder(ff)
        info = probe(ff, c.path)
        dur = info.get('dur') or c.duration_s
        plan = plan_for(dur, size, info.get('h', 1080), info.get('fps', 60))
        parts = plan['parts']
        files = []
        cancel = lambda: t.cancelled
        for i, (st, ln) in enumerate(parts):
            name = share_name(c, i, len(parts))
            dst = os.path.join(TMP_DIR, '%s_%d.mp4' % (name, int(time.time() * 1000) % 100000))
            vk = plan['vkbps']
            for attempt in range(3):
                def prog(x, i=i):
                    self._set(t, 'encode', (i + x) / len(parts),
                              '压缩中 %d%%（%s · %s）' % (int((i + x) / len(parts) * 100), plan['label'],
                                                       ENC_LABEL.get(enc, enc)))
                try:
                    encode_part(ff, enc, c.path, dst, st, ln, plan['height'], plan['fps'], vk,
                                info.get('h'), info.get('fps'), prog, cancel, self._procs, trim=len(parts) > 1)
                except Cancelled:
                    raise
                except RuntimeError:
                    if enc != 'libx264':
                        applog.log.warning('硬件编码 %s 失败，改用 CPU', enc)
                        enc = 'libx264'
                        _ENCODER['name'] = 'libx264'
                        continue
                    raise
                got = os.path.getsize(dst)
                od = out_duration(ff, dst)
                if od and od < ln * 0.97 - 1:
                    raise RuntimeError('压缩结果不完整（%.0f / %.0f 秒）' % (od, ln))
                if got <= HARD_LIMIT:
                    break
                vk = int(vk * 0.85 * HARD_LIMIT / got)
                applog.log.info('分享：%d 字节超标，降到 %dk 重压', got, vk)
            else:
                raise RuntimeError('压不到 100MB 以内')
            files.append((dst, name + '.zip'))
        t.files = files
        self._zip_all(t)

    def _zip_all(self, t):
        """蓝奏不收 mp4，用不压缩的 zip 包一层（手机解压即可）。"""
        out = []
        for src, name in t.files:
            zp = os.path.join(TMP_DIR, name)
            with zipfile.ZipFile(zp, 'w', zipfile.ZIP_STORED, allowZip64=True) as z:
                z.write(src, os.path.splitext(name)[0] + '.mp4')
            if os.path.dirname(os.path.abspath(src)).startswith(os.path.abspath(TMP_DIR)):
                try:
                    os.remove(src)
                except OSError:
                    pass
            if os.path.getsize(zp) > HARD_LIMIT + 500_000:
                raise RuntimeError('文件超过 100MB')
            out.append((zp, name))
        t.files = out

    # ---- 上传线程
    def _client(self, force=False):
        with self._lz_lock:
            if self._lz is not None and not force:
                return self._lz
            cfg = self.main.cfg
            lz = Lanzou()
            ck = unprotect(cfg.get('lanzou_cookie', ''))
            if ck and not force:
                try:
                    lz.set_cookie(json.loads(ck))
                except ValueError:
                    lz.set_cookie(ck)
                if lz.is_logged_in():
                    self._lz = lz
                    return lz
            raise NeedLogin('登录已过期' if ck else '还没登录蓝奏云')

    def _up_loop(self):
        while True:
            t = self._up_q.get()
            if t.cancelled:
                self._fail(t, '已取消')
                continue
            try:
                self._upload(t)
            except Cancelled:
                self._fail(t, '已取消')
            except NeedLogin as ex:
                self.needLogin.emit(str(ex))
                self._fail(t, '蓝奏云登录失败：%s' % ex)
            except Exception as ex:
                applog.log.exception('上传失败')
                self._fail(t, str(ex))

    def _upload(self, t):
        folder = int(self.main.cfg.get('lanzou_folder', -1) or -1)
        pwd = (self.main.cfg.get('lanzou_share_pwd') or '').strip()
        links = []
        n = len(t.files)
        for i, (path, name) in enumerate(t.files):
            fid = None
            for attempt in range(3):
                try:
                    lz = self._client()

                    def prog(x, i=i):
                        self._set(t, 'upload', (i + x) / n, '上传中 %d%%' % int((i + x) / n * 100))
                    fid = lz.upload(path, name, folder, prog, lambda: t.cancelled)
                    break
                except NeedLogin:
                    if attempt >= 1:
                        raise
                    self._lz = None
                    self._client(force=True)       # Cookie 过期：用账号密码重新登录
                except Cancelled:
                    raise
                except Exception as ex:
                    if attempt >= 2:
                        raise
                    applog.log.warning('上传出错，%d 秒后重试：%s', 3 * (attempt + 1), ex)
                    time.sleep(3 * (attempt + 1))
            if pwd:
                lz.set_pwd(fid, pwd)
            url, p = lz.share_info(fid)
            links.append((url, p))
        t.links = links
        rec = {'links': links, 'time': int(time.time()), 'name': os.path.basename(t.clip.path)}
        self.main.cfg.setdefault('share_links', {})[file_key(t.clip.path)] = rec
        self._cleanup(t)     # 上传成功：删掉本地压缩文件（原视频不动）
        self._set(t, 'done', 1.0, '完成')
        self.finished.emit(t)


def cleanup_tmp(max_age=24 * 3600):
    try:
        for f in os.listdir(TMP_DIR):
            p = os.path.join(TMP_DIR, f)
            if time.time() - os.path.getmtime(p) > max_age:
                os.remove(p)
    except OSError:
        pass


def links_text(links):
    out = []
    for i, (u, p) in enumerate(links):
        s = u + (('  提取码：' + p) if p else '')
        if len(links) > 1:
            s = '第%d段 %s' % (i + 1, s)
        out.append(s)
    return '\n'.join(out)
