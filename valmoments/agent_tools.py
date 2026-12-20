# -*- coding: utf-8 -*-
"""维护助手能调用的软件功能（vm_* 工具的实现）。

由本机桥接口在后台线程里调用；需要碰界面 / 软件状态的部分通过 UiCall 切回界面线程执行。
"""
import json
import os
import shutil
import sys
import threading
import time
import urllib.request

from PySide6.QtCore import QObject, Signal

try:
    from . import applog, remote, thumbs
except ImportError:
    from valmoments import applog, remote, thumbs


class UiCall(QObject):
    """在后台线程里调用 run(fn)，fn 会在界面线程执行，结果原样返回（异常也原样抛出）。"""
    _go = Signal(object)

    def __init__(self, parent=None):
        super().__init__(parent)
        self._go.connect(self._exec)

    @staticmethod
    def _exec(job):
        fn, box, ev = job
        try:
            box['r'] = fn()
        except Exception as ex:
            box['e'] = ex
        ev.set()

    def run(self, fn, timeout=30):
        if threading.current_thread() is threading.main_thread():
            return fn()
        box, ev = {}, threading.Event()
        self._go.emit((fn, box, ev))
        if not ev.wait(timeout):
            raise TimeoutError('软件界面忙，等了 %d 秒没响应' % timeout)
        if 'e' in box:
            raise box['e']
        return box.get('r')


def _mb(n):
    return round(n / 1e6, 1)


def _dir_size(d):
    total, n = 0, 0
    if not d or not os.path.isdir(d):
        return 0, 0
    for root, _dirs, files in os.walk(d):
        for f in files:
            try:
                total += os.path.getsize(os.path.join(root, f))
                n += 1
            except OSError:
                pass
    return total, n


def _clear_dir(d, older_than=0):
    """删掉文件夹里的文件（不删文件夹本身）。返回 (个数, 字节)。"""
    n = size = 0
    if not os.path.isdir(d):
        return 0, 0
    now = time.time()
    for root, _dirs, files in os.walk(d):
        for f in files:
            p = os.path.join(root, f)
            try:
                st = os.stat(p)
                if older_than and now - st.st_mtime < older_than:
                    continue
                os.remove(p)
                n += 1
                size += st.st_size
            except OSError:
                pass
    return n, size


def _disk_free(path):
    try:
        u = shutil.disk_usage(path)
        return {'free_gb': round(u.free / 1e9, 1), 'total_gb': round(u.total / 1e9, 1)}
    except OSError:
        return None


CONFIG_KEYS = {
    'autoplay': (bool, '选中视频后自动播放'),
    'auto_next': (bool, '默认打开连播'),
    'stretch': (bool, '播放器拉伸显示（4:3 拉满）'),
    'stretch_mode': (str, '拉伸版生成方式：fast=快速只改显示比例，encode=重新编码'),
    'close_to_tray': (bool, '开启互传时关窗口最小化到托盘'),
    'remote_recv_dir': (str, '手机传来的文件存放文件夹'),
    'volume': (int, '音量 0~100'),
    'agent_fab': (bool, '显示维护助手悬浮按钮'),
}


class Tools:
    def __init__(self, main):
        self.main = main
        self.ui = UiCall(main)

    # ------------------------------------------------------------------ 入口
    def handle(self, action, p):
        fn = getattr(self, 'a_' + action, None)
        if fn is None:
            raise ValueError('没有这个功能：%s' % action)
        return fn(p or {})

    # ------------------------------------------------------------------ 状态
    def a_status(self, p):
        m = self.main

        def snap():
            t = m.transfer
            clips = list(m.clips)
            by = {}
            for c in clips:
                by[c.category] = by.get(c.category, 0) + 1
            return {
                'clips': clips, 'by': by, 'replays': len(m.replays), 'favs': len(m.favs),
                'auto_dirs': list(m.auto_clip_dirs), 'manual_dirs': list(m.cfg.get('clip_dirs', [])),
                'replay_dirs': list(m.auto_replay_dirs) + list(m.cfg.get('replay_dirs', [])),
                'scan_info': m.side_info.text(), 'scanning': bool(m._thread is not None and m._thread.isRunning()),
                'remote_on': t.on, 'port': t.server.port if t.server.httpd else None,
                'tunnel': (t.tunnel.state, t.tunnel.detail), 'host': m.cfg.get('remote_host', ''),
                'stretch_mode': t.hub.stretcher.mode, 'recv': m.cfg.get('remote_recv_dir', ''),
                'version': getattr(m, 'VERSION', ''),
            }
        s = self.ui.run(snap)
        hub = self.main.transfer.hub
        ff = remote.ffmpeg_path()
        enc = hub.stretcher._encoders(ff) if ff else []
        fast_ok = bool(ff) and hub.stretcher._has_bsf(ff, 'h264_metadata')
        st_size, st_n = _dir_size(remote.STRETCH_DIR)
        th_size, th_n = _dir_size(thumbs.CACHE_DIR)
        up_size, up_n = _dir_size(remote.UP_TMP)
        lg_size, _ = _dir_size(applog.log_dir())
        errs, warns, last = self._log_counts()
        drives = {}
        for d in s['auto_dirs'] + s['manual_dirs'] + [remote.LOCAL]:
            root = os.path.splitdrive(os.path.abspath(d))[0] or '/'
            if root not in drives:
                drives[root] = _disk_free(d if os.path.isdir(d) else os.path.dirname(d) or d)
        stats = hub.recent_stats(12)
        speed = {}
        for x in stats:
            k = x.get('via', '?')
            speed.setdefault(k, []).append(x.get('mbps', 0))
        return {
            '软件': {'版本': s['version'], '安装目录': remote.app_dir(), '数据目录': remote.LOCAL,
                   '日志目录': applog.log_dir()},
            '视频库': {'视频数': len(s['clips']), '按类型': s['by'], '对局回放': s['replays'], '收藏': s['favs'],
                    '总大小GB': round(sum(c.size for c in s['clips']) / 1e9, 2), '自动找到的目录': s['auto_dirs'],
                    '手动添加的目录': s['manual_dirs'], '扫描信息': s['scan_info'], '正在扫描': s['scanning']},
            '手机互传': {'已开启': s['remote_on'], '服务端口': s['port'], '隧道状态': s['tunnel'][0],
                     '隧道说明': s['tunnel'][1], '域名': s['host'], '局域网IP': remote.lan_ips(),
                     '公网IPv6': remote.ipv6_addrs(), '待手机领取': len(hub.queue_items()), '接收文件夹': s['recv'],
                     '最近发送速度MBps(按线路)': {k: v[-5:] for k, v in speed.items()}},
            'ffmpeg': {'路径': ff or '没有', '硬件/系统编码器': enc, '支持快速拉伸': fast_ok, '拉伸方式': s['stretch_mode']},
            '缓存': {'拉伸版MB': _mb(st_size), '拉伸版个数': st_n, '封面MB': _mb(th_size), '封面个数': th_n,
                   '上传临时MB': _mb(up_size), '上传临时个数': up_n, '日志MB': _mb(lg_size)},
            '磁盘剩余': drives,
            '今天日志': {'错误': errs, '警告': warns, '最近几条错误或警告': last},
        }

    @staticmethod
    def _log_lines(days=1):
        d = applog.log_dir()
        try:
            files = sorted(n for n in os.listdir(d) if n.endswith('.log'))[-max(1, min(int(days), 7)):]
        except OSError:
            return []
        lines = []
        for n in files:
            try:
                with open(os.path.join(d, n), encoding='utf-8', errors='replace') as f:
                    for ln in f:
                        lines.append((n[:-4], ln.rstrip('\n')))
            except OSError:
                pass
        return lines

    def _log_counts(self):
        errs = warns = 0
        last = []
        for _day, ln in self._log_lines(1):
            if '[ERROR]' in ln:
                errs += 1
                last.append(ln[:240])
            elif '[WARNING]' in ln:
                warns += 1
                last.append(ln[:240])
        return errs, warns, last[-5:]

    # ------------------------------------------------------------------ 视频
    def a_clips(self, p):
        q = str(p.get('query') or '').strip().lower()
        kind = str(p.get('kind') or '').strip().lower()
        limit = max(1, min(int(p.get('limit') or 30), 200))
        m = self.main
        clips, favs = self.ui.run(lambda: (list(m.clips), set(m.favs)))
        out = []
        for c in clips:
            if kind == 'fav' and c.path not in favs:
                continue
            if kind and kind != 'fav' and c.category != kind:
                continue
            if q and q not in ('%s %s %s %s' % (c.agent, c.map, c.name, c.type_name)).lower():
                continue
            out.append({'id': remote.clip_id(c.path), '标题': ' · '.join(x for x in (c.agent, c.type_name, c.map) if x),
                        '时长秒': c.duration_s, '大小MB': _mb(c.size), '日期': c.date_str, '分辨率': c.resolution,
                        '路径': c.path})
        out.sort(key=lambda x: x['日期'], reverse=True)
        return {'共': len(out), '列表': out[:limit]}

    def _clip(self, cid):
        if not cid:
            raise ValueError('要给 clip_id（先用 vm_clips 查）')
        m = self.main
        for c in self.ui.run(lambda: list(m.clips)):
            if remote.clip_id(c.path) == cid:
                return c
        raise ValueError('没有这个视频：%s' % cid)

    # ------------------------------------------------------------------ 日志
    def a_logs(self, p):
        n = max(10, min(int(p.get('lines') or 120), 600))
        kw = str(p.get('keyword') or '')
        lv = str(p.get('level') or '').upper()
        rows = []
        for day, ln in self._log_lines(p.get('days') or 1):
            if kw and kw not in ln:
                continue
            if lv == 'ERROR' and '[ERROR]' not in ln:
                continue
            if lv == 'WARNING' and '[WARNING]' not in ln and '[ERROR]' not in ln:
                continue
            rows.append('%s %s' % (day, ln[:400]))
        return '\n'.join(rows[-n:]) or '（没有符合条件的日志）'

    # ------------------------------------------------------------------ 互传
    def a_transfer(self, p):
        act = str(p.get('action') or 'status')
        m = self.main
        t = m.transfer
        hub = t.hub
        if act == 'status':
            return {'已开启': t.on, '服务端口': t.server.port if t.server.httpd else None,
                    '隧道': [t.tunnel.state, t.tunnel.detail], '直连地址': hub.direct_urls,
                    '公网IPv6': remote.ipv6_addrs(), '最近发送': hub.recent_stats(20),
                    '说明': 'via=外网 是走 Cloudflare；IPv6直连 / 局域网 不经过 Cloudflare。mbps 单位是 MB/s。'}
        if act == 'queue':
            return hub.queue_items(pending_only=False)[-30:]
        if act == 'send':
            c = self._clip(p.get('clip_id'))
            variant = 'stretch' if p.get('variant') == 'stretch' else 'orig'

            def go():
                if not t.on:
                    raise RuntimeError('手机互传没开启')
                x = t.enqueue(c, variant)
                if x is None:
                    raise RuntimeError('拉伸版需要 ffmpeg，安装包里没找到')
                m.transfer_page._queue_row(x)
                return x
            return {'已加入队列': self.ui.run(go), '提示': '手机打开 App 时会自动领取下载'}
        if act == 'remove':
            hub.queue_remove(str(p.get('qid') or ''))
            self.ui.run(m.transfer_page._fill_queue)
            return '已移除'
        if act == 'clear_done':
            self.ui.run(m.transfer_page._clear_done)
            return '已清除已完成的记录'
        if act == 'restart_server':
            def go():
                if not t.on:
                    raise RuntimeError('手机互传没开启')
                t.stop()
                t.start()
                return {'端口': t.server.port}
            return self.ui.run(go)
        if act == 'restart_tunnel':
            def go():
                host = m.cfg.get('remote_host')
                if not (t.on and host and t.tunnel.installed() and t.tunnel.tunnel_id()):
                    raise RuntimeError('隧道还没设置好或互传没开启')
                t.tunnel.start(host, t.server.port)
                return '隧道正在重连'
            return self.ui.run(go)
        if act == 'toggle':
            on = bool(p.get('on'))
            self.ui.run(lambda: m.transfer_page.cb_on.setChecked(on))
            return '手机互传已%s' % ('开启' if on else '关闭')
        if act == 'speedtest':
            return self._speedtest()
        raise ValueError('不认识的 action：%s' % act)

    def _speedtest(self):
        """电脑本机能力：读盘速度 + 本机回环通过互传服务的速度（排除电脑本身是瓶颈）。"""
        m = self.main
        clips = sorted(self.ui.run(lambda: list(m.clips)), key=lambda c: -c.size)
        if not clips:
            raise RuntimeError('视频库是空的')
        c = clips[0]
        res = {'测试文件': os.path.basename(c.path), '大小MB': _mb(c.size)}
        n = 0
        t0 = time.time()
        with open(c.path, 'rb') as f:
            while n < 300 * 1024 * 1024:
                b = f.read(4 * 1024 * 1024)
                if not b:
                    break
                n += len(b)
        res['读盘MBps'] = round(n / 1e6 / max(0.001, time.time() - t0), 1)
        t = m.transfer
        if t.server.httpd:
            url = 'http://127.0.0.1:%d/api/file/%s?v=orig' % (t.server.port, remote.clip_id(c.path))
            req = urllib.request.Request(url, headers={'X-VM-Token': t.hub.token, 'Range': 'bytes=0-%d' % (200 * 1024 * 1024 - 1)})
            n = 0
            t0 = time.time()
            opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
            with opener.open(req, timeout=30) as r:
                while True:
                    b = r.read(1024 * 1024)
                    if not b:
                        break
                    n += len(b)
            res['本机互传服务MBps'] = round(n / 1e6 / max(0.001, time.time() - t0), 1)
        else:
            res['本机互传服务MBps'] = '互传没开启，没测'
        res['说明'] = '这两个数都远大于手机实际速度时，说明瓶颈在网络（宽带上行 / Cloudflare 线路），不在电脑。'
        return res

    # ------------------------------------------------------------------ 拉伸版
    def a_stretch(self, p):
        act = str(p.get('action') or 'status')
        st = self.main.transfer.hub.stretcher
        if act == 'status':
            c = self._clip(p.get('clip_id'))
            return dict(st.status(c.path), 方式=st.mode)
        if act == 'prepare':
            c = self._clip(p.get('clip_id'))
            return dict(st.ensure(c.path, c.duration_s), 方式=st.mode)
        if act == 'test':
            if p.get('clip_id'):
                c = self._clip(p.get('clip_id'))
            else:
                m = self.main
                cs = [x for x in self.ui.run(lambda: list(m.clips)) if x.duration_s > 0]
                if not cs:
                    raise RuntimeError('视频库是空的')
                c = min(cs, key=lambda x: x.duration_s)
            if not remote.ffmpeg_path():
                return {'结果': '失败', '原因': '安装包里没有 ffmpeg'}
            t0 = time.time()
            s = st.ensure(c.path, c.duration_s)
            while s.get('state') in ('queued', 'working') and time.time() - t0 < 180:
                time.sleep(0.5)
                s = st.status(c.path)
            return {'视频': os.path.basename(c.path), '时长秒': c.duration_s, '方式': st.mode, '状态': s,
                    '用时秒': round(time.time() - t0, 1),
                    '结果MB': _mb(s.get('size', 0)) if s.get('state') == 'ready' else None,
                    '原视频MB': _mb(c.size)}
        raise ValueError('不认识的 action：%s' % act)

    # ------------------------------------------------------------------ 维护
    def a_maintain(self, p):
        act = str(p.get('action') or '')
        m = self.main
        if act == 'rescan':
            self.ui.run(m.rescan)
            return '已开始重新扫描，几秒后用 vm_status 看结果'
        if act == 'disk_usage':
            out = {}
            for k, d in (('拉伸版缓存', remote.STRETCH_DIR), ('封面缓存', thumbs.CACHE_DIR), ('上传临时', remote.UP_TMP),
                         ('日志', applog.log_dir()), ('维护助手', os.path.join(remote.LOCAL, 'agent')),
                         ('隧道组件', remote.BIN_DIR)):
                size, n = _dir_size(d)
                out[k] = {'MB': _mb(size), '文件数': n, '路径': d}
            vids = self.ui.run(lambda: list(m.clips))
            out['视频'] = {'GB': round(sum(c.size for c in vids) / 1e9, 2), '个数': len(vids)}
            return out
        if act == 'clear_thumbs':
            n, size = _clear_dir(thumbs.CACHE_DIR)
            return '已删除 %d 个封面缓存（%.1f MB），之后会自动重新生成' % (n, size / 1e6)
        if act == 'clear_stretch_cache':
            n, size = _clear_dir(remote.STRETCH_DIR)
            with m.transfer.hub.stretcher.lock:
                m.transfer.hub.stretcher.jobs.clear()
            return '已删除 %d 个拉伸版文件（%.1f MB）' % (n, size / 1e6)
        if act == 'clear_upload_tmp':
            n, size = _clear_dir(remote.UP_TMP, older_than=3600)
            return '已删除 %d 个超过 1 小时的上传临时分片（%.1f MB）' % (n, size / 1e6)
        if act == 'reset_window':
            def go():
                m.cfg.pop('geometry', None)
                m.cfg.pop('split', None)
                m.save()
                if m.isMaximized() or m.isFullScreen():
                    m.showNormal()
                scr = m.screen().availableGeometry()
                w, h = min(1500, scr.width() - 80), min(900, scr.height() - 80)
                m.setGeometry(scr.x() + (scr.width() - w) // 2, scr.y() + (scr.height() - h) // 2, w, h)
                return '窗口已重置到 %dx%d 并居中' % (w, h)
            return self.ui.run(go)
        if act == 'open_folder':
            target = str(p.get('target') or 'logs')
            d = {'logs': applog.log_dir(), 'config': os.path.dirname(getattr(m, 'CFG_PATH', '') or '') or remote.LOCAL,
                 'cache': remote.LOCAL, 'recv': m.cfg.get('remote_recv_dir', ''),
                 'videos': (m.auto_clip_dirs or m.cfg.get('clip_dirs') or [''])[0]}.get(target)
            if not d or not os.path.isdir(d):
                raise ValueError('没有这个文件夹：%s' % target)
            if sys.platform.startswith('win'):
                os.startfile(d)
            return '已打开 %s' % d
        raise ValueError('不认识的 action：%s' % act)

    # ------------------------------------------------------------------ 设置
    def a_config(self, p):
        act = str(p.get('action') or 'get')
        m = self.main
        if act == 'get':
            cfg = self.ui.run(lambda: dict(m.cfg))
            return {k: {'当前值': cfg.get(k), '说明': d} for k, (_t, d) in CONFIG_KEYS.items()}
        if act == 'set':
            k = str(p.get('key') or '')
            if k not in CONFIG_KEYS:
                raise ValueError('这个设置不能改：%s（能改的见 get）' % k)
            typ = CONFIG_KEYS[k][0]
            v = p.get('value')
            if typ is bool:
                v = v if isinstance(v, bool) else str(v).lower() in ('1', 'true', 'yes', 'on', '是', '开')
            elif typ is int:
                v = int(v)
            else:
                v = str(v or '')
            if k == 'stretch_mode' and v not in ('fast', 'encode'):
                raise ValueError('stretch_mode 只能是 fast 或 encode')
            if k == 'volume':
                v = max(0, min(100, v))
            if k == 'remote_recv_dir':
                os.makedirs(v, exist_ok=True)

            def go():
                old = m.cfg.get(k)
                m.cfg[k] = v
                m.save()
                apply = getattr(m, 'apply_setting', None)
                if apply:
                    apply(k, v)
                return {'设置': k, '原来': old, '现在': v}
            return self.ui.run(go)
        raise ValueError('不认识的 action：%s' % act)


def paths_text(main):
    lines = ['- 软件安装目录：%s' % remote.app_dir(),
             '- 设置文件：%s' % getattr(main, 'CFG_PATH', ''),
             '- 数据/缓存目录：%s（stretch=拉伸版缓存，thumbs=封面，upload_tmp=手机上传分片，cloudflare=隧道配置）' % remote.LOCAL,
             '- 日志目录：%s（每天一个 .log）' % applog.log_dir()]
    for d in list(main.auto_clip_dirs) + list(main.cfg.get('clip_dirs', [])):
        lines.append('- 视频目录：%s' % d)
    return '\n'.join(lines)


def to_json(x):
    return json.dumps(x, ensure_ascii=False, default=str)
