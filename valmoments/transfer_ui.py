# -*- coding: utf-8 -*-
"""「手机互传」面板：开关、Cloudflare 隧道一键设置、配对二维码、传输记录、选项。"""
import json
import os
import secrets
import sys
import threading
import time

from PySide6.QtCore import QObject, QRectF, QSize, Qt, QTimer, QUrl, Signal
from PySide6.QtGui import QColor, QDesktopServices, QImage, QImageReader, QPainter, QPixmap
from PySide6.QtWidgets import (QCheckBox, QComboBox, QFileDialog, QFrame, QHBoxLayout, QLabel, QLineEdit, QListWidget,
                               QListWidgetItem, QMessageBox, QProgressBar, QPushButton, QScrollArea, QVBoxLayout,
                               QWidget)

try:
    from . import remote, applog
    from .thumbs import _cache_path, THUMB_W, THUMB_H
except ImportError:   # 直接运行
    from valmoments import remote, applog
    from valmoments.thumbs import _cache_path, THUMB_W, THUMB_H

RUN_KEY = r'Software\Microsoft\Windows\CurrentVersion\Run'
RUN_NAME = 'ValMomentsManager'


# ---------------------------------------------------------------------- 开机自启

def autostart_get():
    if not sys.platform.startswith('win'):
        return False
    try:
        import winreg
        with winreg.OpenKey(winreg.HKEY_CURRENT_USER, RUN_KEY) as k:
            winreg.QueryValueEx(k, RUN_NAME)
            return True
    except OSError:
        return False


def autostart_set(on):
    if not sys.platform.startswith('win'):
        return
    import winreg
    with winreg.OpenKey(winreg.HKEY_CURRENT_USER, RUN_KEY, 0, winreg.KEY_SET_VALUE) as k:
        if on:
            exe = sys.executable if getattr(sys, 'frozen', False) else '"%s" "%s"' % (
                sys.executable, os.path.abspath(sys.argv[0]))
            cmd = ('"%s" --tray' % exe) if getattr(sys, 'frozen', False) else exe + ' --tray'
            winreg.SetValueEx(k, RUN_NAME, 0, winreg.REG_SZ, cmd)
        else:
            try:
                winreg.DeleteValue(k, RUN_NAME)
            except OSError:
                pass


# ---------------------------------------------------------------------- 封面给手机用

def thumb_for(poster):
    """服务器线程里调用：返回封面 JPG 路径（没有就现做一张）。QImage 可以在后台线程用。"""
    if not poster:
        return None
    cp = _cache_path(poster)
    if os.path.isfile(cp):
        return cp
    r = QImageReader(poster)
    r.setAutoTransform(True)
    img = r.read()
    if img.isNull():
        return None
    img = img.scaled(THUMB_W, THUMB_H, Qt.KeepAspectRatioByExpanding, Qt.SmoothTransformation)
    x = max(0, (img.width() - THUMB_W) // 2)
    y = max(0, (img.height() - THUMB_H) // 2)
    img = img.copy(x, y, THUMB_W, THUMB_H)
    try:
        os.makedirs(os.path.dirname(cp), exist_ok=True)
        img.save(cp, 'JPG', 85)
        return cp
    except Exception:
        return None


def qr_pixmap(text, size=220):
    try:
        import qrcode
    except Exception:
        return None
    q = qrcode.QRCode(border=2, error_correction=qrcode.constants.ERROR_CORRECT_M)
    q.add_data(text)
    q.make(fit=True)
    m = q.get_matrix()
    n = len(m)
    img = QImage(size, size, QImage.Format_RGB32)
    img.fill(QColor('#ffffff'))
    p = QPainter(img)
    p.setPen(Qt.NoPen)
    p.setBrush(QColor('#000000'))
    cell = size / n
    for y, row in enumerate(m):
        for x, v in enumerate(row):
            if v:
                p.drawRect(QRectF(x * cell, y * cell, cell + 0.6, cell + 0.6))
    p.end()
    return QPixmap.fromImage(img)


# ---------------------------------------------------------------------- 管理器

class TransferManager(QObject):
    """把 remote 的 Hub / Server / Tunnel 接到界面上。所有后台回调都转成信号回到界面线程。"""
    event = Signal(str, dict)
    tunnelState = Signal(str, str)
    stepText = Signal(str)
    setupDone = Signal(bool, str)

    def __init__(self, main):
        super().__init__(main)
        self.main = main
        cfg = main.cfg
        remote.set_logger(applog.log)
        cfg.setdefault('remote_on', False)
        cfg.setdefault('remote_host', '')
        cfg.setdefault('remote_recv_dir', os.path.join(os.path.expanduser('~'), 'Downloads', '手机传来的'))
        cfg.setdefault('close_to_tray', True)
        if not cfg.get('remote_token'):
            cfg['remote_token'] = secrets.token_urlsafe(24)
        self.hub = remote.Hub()
        self.hub.token = cfg['remote_token']
        self.hub.recv_dir = cfg['remote_recv_dir']
        self.hub.version = getattr(main, 'VERSION', '')
        self.hub.thumb_fn = thumb_for
        self.hub.on_event = lambda k, d: self.event.emit(k, d)
        cfg.setdefault('stretch_mode', 'fast')
        self.hub.stretcher.mode = cfg['stretch_mode']
        self.server = remote.Server(self.hub)
        self._direct_timer = QTimer(self, interval=60000)
        self._direct_timer.timeout.connect(self.refresh_direct)
        self.tunnel = remote.Tunnel()
        self.tunnel.on_state = lambda s, d: self.tunnelState.emit(s, d)
        self._busy = False

    @property
    def on(self):
        return bool(self.main.cfg.get('remote_on'))

    def set_clips(self, clips):
        self.hub.set_clips(clips)

    def direct_urls(self):
        port = self.server.port if self.server.httpd else remote.DEFAULT_PORT
        urls = ['http://%s:%d' % (ip, port) for ip in remote.lan_ips()]
        urls += ['http://[%s]:%d' % (ip, port) for ip in remote.ipv6_addrs()]
        return urls

    def refresh_direct(self):
        """局域网 IP 和 IPv6 地址会变（IPv6 临时地址一天一换），定时刷新给手机。后台线程做，不卡界面。"""
        def work():
            try:
                self.hub.direct_urls = self.direct_urls()
            except Exception:
                pass
        threading.Thread(target=work, daemon=True).start()

    def start(self):
        if not self.server.start():
            self.tunnelState.emit('error', '本地服务启动失败（端口被占用？）')
            return
        self.refresh_direct()
        self._direct_timer.start()
        host = self.main.cfg.get('remote_host')
        if host and self.tunnel.installed() and self.tunnel.tunnel_id():
            self.tunnel.start(host, self.server.port)
        else:
            self.tunnelState.emit('off', '只在局域网可用（还没设置域名）')

    def stop(self):
        self._direct_timer.stop()
        self.tunnel.stop()
        self.server.stop()
        self.tunnelState.emit('off', '已关闭')

    def reset_token(self):
        self.main.cfg['remote_token'] = secrets.token_urlsafe(24)
        self.hub.token = self.main.cfg['remote_token']

    def pair_payload(self):
        urls = []
        host = self.main.cfg.get('remote_host')
        if host:
            urls.append('https://' + host)
        urls += self.direct_urls()
        js = json.dumps({'app': 'valmoments', 'v': 1, 'n': self.hub.pc_name, 'u': urls,
                         't': self.hub.token}, separators=(',', ':'), ensure_ascii=False)
        import base64
        return 'valmoments://pair?d=' + base64.urlsafe_b64encode(js.encode('utf-8')).decode().rstrip('=')

    # ---- 一键设置（后台线程）
    def run_setup(self, hostname):
        if self._busy:
            return
        self._busy = True
        threading.Thread(target=self._setup, args=(hostname,), daemon=True).start()

    def _setup(self, hostname):
        t = self.tunnel
        try:
            if not t.installed():
                self.stepText.emit('① 正在下载隧道组件（约 56MB）…')
                last = [0]

                def prog(got, total):
                    if time.time() - last[0] > 0.3:
                        last[0] = time.time()
                        self.stepText.emit('① 正在下载隧道组件… %.0f / %.0f MB' % (got / 1e6, (total or 56e6) / 1e6))
                t.download(prog)
            if not t.authorized():
                self.stepText.emit('② 浏览器已打开：登录 Cloudflare，选你的域名，点「Authorize / 授权」…')
                t.login(on_url=lambda u: self.stepText.emit(
                    '② 浏览器已打开：登录 Cloudflare，选你的域名，点「Authorize / 授权」。'
                    '浏览器没弹出来的话，复制这个链接打开：\n' + u))
            self.stepText.emit('③ 正在建隧道并绑定 %s …' % hostname)
            t.setup(hostname)
            self.setupDone.emit(True, hostname)
        except Exception as ex:
            applog.log.warning('隧道设置失败：%s', ex)
            self.setupDone.emit(False, str(ex))
        finally:
            self._busy = False

    def enqueue(self, clip, variant):
        if variant == 'stretch' and not remote.ffmpeg_path():
            return None
        return self.hub.enqueue(clip, variant)


# ---------------------------------------------------------------------- 面板

class TransferPage(QScrollArea):
    back = Signal()

    def __init__(self, main, mgr):
        super().__init__()
        self.main, self.mgr = main, mgr
        self.setWidgetResizable(True)
        self.setFrameShape(QFrame.NoFrame)
        outer = QWidget()
        outer.setObjectName('settings')
        self.setWidget(outer)
        ol = QHBoxLayout(outer)
        ol.setContentsMargins(24, 20, 24, 28)
        body = QWidget()
        body.setMaximumWidth(1000)
        ol.addStretch(1)
        ol.addWidget(body, 30)
        ol.addStretch(1)
        lay = QVBoxLayout(body)
        lay.setContentsMargins(0, 0, 0, 0)
        lay.setSpacing(14)

        top = QHBoxLayout()
        h = QLabel('手机互传')
        h.setObjectName('h1')
        top.addWidget(h)
        top.addStretch()
        b = QPushButton('← 返回视频库')
        b.clicked.connect(self.back)
        top.addWidget(b)
        lay.addLayout(top)

        # ---- 连接
        c = self._card(lay, '连接', '电脑开着、软件开着，手机在哪都能连：通过你自己域名上的 Cloudflare 隧道（免费，HTTPS）。'
                                  '同一个 Wi-Fi 时手机会自动走局域网，更快。')
        row = QHBoxLayout()
        self.dot = QLabel('●')
        self.state = QLabel('')
        self.state.setWordWrap(True)
        row.addWidget(self.dot)
        row.addWidget(self.state, 1)
        self.cb_on = QCheckBox('开启手机互传')
        self.cb_on.setChecked(mgr.on)
        self.cb_on.toggled.connect(self._toggle)
        row.addWidget(self.cb_on)
        c.addLayout(row)
        row = QHBoxLayout()
        lab = QLabel('域名')
        lab.setFixedWidth(60)
        self.host = QLineEdit(main.cfg.get('remote_host', ''))
        self.host.setPlaceholderText('例如 vm.你的域名.com（这个域名要托管在 Cloudflare）')
        self.b_setup = QPushButton('一键设置')
        self.b_setup.setObjectName('primary')
        self.b_setup.clicked.connect(self._setup)
        row.addWidget(lab)
        row.addWidget(self.host, 1)
        row.addWidget(self.b_setup)
        c.addLayout(row)
        self.step = QLabel('')
        self.step.setTextInteractionFlags(Qt.TextSelectableByMouse)
        self.step.setObjectName('sub')
        self.step.setWordWrap(True)
        c.addWidget(self.step)
        row = QHBoxLayout()
        self.b_local = QPushButton('下载不了？选择本地的 cloudflared.exe')
        self.b_local.setObjectName('link')
        self.b_local.setCursor(Qt.PointingHandCursor)
        self.b_local.clicked.connect(self._pick_exe)
        self.b_reauth = QPushButton('重新授权 / 换域名')
        self.b_reauth.setObjectName('link')
        self.b_reauth.setCursor(Qt.PointingHandCursor)
        self.b_reauth.clicked.connect(self._reauth)
        row.addWidget(self.b_local)
        row.addWidget(self.b_reauth)
        row.addStretch()
        c.addLayout(row)
        self.routes = QLabel('')
        self.routes.setObjectName('sub')
        self.routes.setWordWrap(True)
        self.routes.setTextInteractionFlags(Qt.TextSelectableByMouse)
        c.addWidget(self.routes)

        # ---- 配对
        c = self._card(lay, '配对手机', '① 手机相机或浏览器扫左边的码，下载安装「精彩瞬间」App（安卓）。'
                                    '② 打开 App 点「扫码配对」扫右边的码，只需要一次。配对码别外传，拿到它就能连你的电脑。')
        row = QHBoxLayout()
        acol = QVBoxLayout()
        self.qr_app = QLabel()
        self.qr_app.setFixedSize(QSize(160, 160))
        self.qr_app.setAlignment(Qt.AlignCenter)
        self.qr_app.setStyleSheet('background:#fff;border-radius:8px;color:#333;')
        acol.addWidget(self.qr_app)
        av = remote.apk_version()
        l = QLabel('① 安装 App' + ('（%s）' % av if av else ''))
        l.setAlignment(Qt.AlignCenter)
        acol.addWidget(l)
        acol.addStretch()
        row.addLayout(acol)
        row.addSpacing(12)
        pcol = QVBoxLayout()
        self.qr = QLabel()
        self.qr.setFixedSize(QSize(220, 220))
        self.qr.setAlignment(Qt.AlignCenter)
        self.qr.setStyleSheet('background:#fff;border-radius:8px;color:#333;')
        pcol.addWidget(self.qr)
        l = QLabel('② 配对')
        l.setAlignment(Qt.AlignCenter)
        pcol.addWidget(l)
        pcol.addStretch()
        row.addLayout(pcol)
        row.addSpacing(12)
        col = QVBoxLayout()
        self.addr = QLabel('')
        self.addr.setObjectName('mono')
        self.addr.setTextInteractionFlags(Qt.TextSelectableByMouse)
        self.addr.setWordWrap(True)
        col.addWidget(self.addr)
        b = QPushButton('复制配对信息（扫不了码时，在 App 里点「粘贴配对信息」）')
        b.clicked.connect(self._copy_pair)
        col.addWidget(b, 0, Qt.AlignLeft)
        b = QPushButton('重置配对（已配对的手机要重新扫码）')
        b.clicked.connect(self._reset_pair)
        col.addWidget(b, 0, Qt.AlignLeft)
        col.addStretch()
        row.addLayout(col, 1)
        c.addLayout(row)

        # ---- 记录
        c = self._card(lay, '传输记录', '在视频上右键「发到手机」，手机打开 App 时会自动下载。手机传来的文件存在下面的接收文件夹。')
        self.list = QListWidget()
        self.list.setObjectName('dirs')
        self.list.setMinimumHeight(180)
        c.addWidget(self.list)
        self.up_bar = QProgressBar()
        self.up_bar.setFixedHeight(4)
        self.up_bar.setTextVisible(False)
        self.up_bar.hide()
        c.addWidget(self.up_bar)
        row = QHBoxLayout()
        b = QPushButton('打开接收文件夹')
        b.clicked.connect(self._open_recv)
        row.addWidget(b)
        b = QPushButton('清除已完成')
        b.clicked.connect(self._clear_done)
        row.addWidget(b)
        row.addStretch()
        c.addLayout(row)

        # ---- 选项
        c = self._card(lay, '选项')
        row = QHBoxLayout()
        lab = QLabel('接收文件夹')
        lab.setFixedWidth(80)
        self.recv = QLabel(main.cfg['remote_recv_dir'])
        self.recv.setObjectName('mono')
        b = QPushButton('更改…')
        b.clicked.connect(self._pick_recv)
        row.addWidget(lab)
        row.addWidget(self.recv, 1)
        row.addWidget(b)
        c.addLayout(row)
        row = QHBoxLayout()
        lab = QLabel('拉伸版')
        lab.setFixedWidth(80)
        self.cb_stretch = QComboBox()
        self.cb_stretch.addItem('快速：只改显示比例，几秒完成，画质和原视频一样', 'fast')
        self.cb_stretch.addItem('重新编码：真的把画面拉宽，任何播放器都拉伸，较慢', 'encode')
        self.cb_stretch.setCurrentIndex(0 if main.cfg.get('stretch_mode', 'fast') == 'fast' else 1)
        self.cb_stretch.currentIndexChanged.connect(self._stretch_mode)
        row.addWidget(lab)
        row.addWidget(self.cb_stretch, 1)
        c.addLayout(row)
        self.cb_auto = QCheckBox('开机自动启动（在托盘里后台运行）')
        self.cb_auto.setChecked(autostart_get())
        self.cb_auto.toggled.connect(self._autostart)
        c.addWidget(self.cb_auto)
        self.cb_tray = QCheckBox('开启互传时，关闭窗口改为最小化到托盘（保持手机能连）')
        self.cb_tray.setChecked(bool(main.cfg.get('close_to_tray', True)))
        self.cb_tray.toggled.connect(lambda v: (main.cfg.__setitem__('close_to_tray', bool(v)), main.save()))
        c.addWidget(self.cb_tray)
        lay.addStretch()

        mgr.tunnelState.connect(self._state)
        mgr.stepText.connect(self.step.setText)
        mgr.setupDone.connect(self._setup_done)
        mgr.event.connect(self._event)
        self._rows = {}
        self._state(mgr.tunnel.state, '')
        self.refresh()

    @staticmethod
    def _card(parent_lay, title, desc=''):
        f = QFrame()
        f.setObjectName('card')
        v = QVBoxLayout(f)
        v.setContentsMargins(18, 14, 18, 16)
        v.setSpacing(10)
        t = QLabel(title)
        t.setObjectName('h2')
        v.addWidget(t)
        if desc:
            d = QLabel(desc)
            d.setObjectName('sub')
            d.setWordWrap(True)
            v.addWidget(d)
        parent_lay.addWidget(f)
        return v

    def _stretch_mode(self, i):
        m = self.cb_stretch.itemData(i) or 'fast'
        self.main.cfg['stretch_mode'] = m
        self.mgr.hub.stretcher.mode = m
        self.main.save()

    # ---- 刷新
    def refresh(self):
        lan = remote.lan_ips()
        v6 = remote.ipv6_addrs()
        t = '直连线路：局域网 %s' % ('、'.join(lan) if lan else '无')
        if v6:
            t += '；IPv6 %s —— 手机在外面用 5G / 别的 Wi-Fi 时会先试直连，通了就不绕 Cloudflare，速度取决于家里宽带上行。' % v6[0]
        else:
            t += '；这台电脑没有公网 IPv6，手机在外面只能走 Cloudflare 隧道（国内到 Cloudflare 的线路慢）。'
        self.routes.setText(t)
        url = self.app_url()
        apm = qr_pixmap(url, 160) if (self.mgr.on and url) else None
        if apm is not None:
            self.qr_app.setPixmap(apm)
            self.qr_app.setToolTip(url)
        else:
            self.qr_app.setPixmap(QPixmap())
            self.qr_app.setText('先开启手机互传' if not self.mgr.on else '安装包里\n没有手机 App')
        pm = qr_pixmap(self.mgr.pair_payload()) if self.mgr.on else None
        if pm is not None:
            self.qr.setPixmap(pm)
        else:
            self.qr.setPixmap(QPixmap())
            self.qr.setText('先开启手机互传')
        host = self.main.cfg.get('remote_host')
        lines = []
        if host:
            lines.append('外网：https://' + host)
        port = self.mgr.server.port if self.mgr.server.httpd else remote.DEFAULT_PORT
        for ip in remote.lan_ips():
            lines.append('局域网：http://%s:%d' % (ip, port))
        self.addr.setText('\n'.join(lines) or '—')
        self._fill_queue()

    def app_url(self):
        if not remote.apk_path():
            return ''
        host = self.main.cfg.get('remote_host')
        if host and self.mgr.tunnel.state == 'connected':
            return 'https://%s/app' % host
        ips = remote.lan_ips()
        port = self.mgr.server.port if self.mgr.server.httpd else remote.DEFAULT_PORT
        return ('http://%s:%d/app' % (ips[0], port)) if ips else ('https://%s/app' % host if host else '')

    def _fill_queue(self):
        for qid in [k for k in self._rows if k.startswith('q:')]:
            it = self._rows.pop(qid)
            self.list.takeItem(self.list.row(it))
        for x in self.mgr.hub.queue_items(pending_only=False)[-50:]:
            self._queue_row(x)

    def _queue_row(self, x):
        k = 'q:' + x['qid']
        v = '拉伸版' if x['variant'] == 'stretch' else '原视频'
        t = '→ 发到手机  %s（%s）  %s' % (x.get('name', ''), v, '已领取' if x.get('state') == 'done' else '等手机领取')
        it = self._rows.get(k)
        if it is None:
            it = QListWidgetItem(t)
            it.setData(Qt.UserRole, k)
            self.list.insertItem(0, it)
            self._rows[k] = it
        else:
            it.setText(t)

    def _state(self, s, detail):
        col = {'connected': '#4cc38a', 'starting': '#f5c451', 'error': '#f27d8a'}.get(s, '#8a8a8a')
        self.dot.setStyleSheet('color:%s;font-size:14px;' % col)
        if not self.mgr.on:
            txt = '未开启'
        elif s == 'connected':
            txt = '外网已连通：https://%s  ·  %s' % (self.main.cfg.get('remote_host'), detail)
        else:
            txt = detail or {'starting': '正在连接…', 'error': '连接出错'}.get(s, '只在局域网可用')
        self.state.setText(txt)
        self.main.set_transfer_badge(s if self.mgr.on else 'off')
        if s == 'connected' and getattr(self, '_last_s', '') != s:
            self.refresh()
        self._last_s = s

    # ---- 动作
    def _toggle(self, on):
        self.main.cfg['remote_on'] = bool(on)
        self.main.save()
        if on:
            self.mgr.start()
        else:
            self.mgr.stop()
        self.refresh()
        self.main.update_tray()

    def _setup(self):
        host = self.host.text().strip()
        if not host:
            self.step.setText('先填一个域名，例如 vm.你的域名.com')
            return
        if not self.cb_on.isChecked():
            self.cb_on.setChecked(True)
        self.b_setup.setEnabled(False)
        self.mgr.run_setup(host)

    def _setup_done(self, ok, msg):
        self.b_setup.setEnabled(True)
        if ok:
            self.main.cfg['remote_host'] = msg
            self.main.save()
            self.step.setText('设置完成。以后打开软件会自动连上，不用再设置。')
            self.mgr.stop()
            self.mgr.start()
            self.refresh()
        else:
            self.step.setText('没成功：%s' % msg)

    def _reauth(self):
        if QMessageBox.question(self, '重新授权', '会删掉现在的隧道设置，重新走一遍授权和绑定域名。继续？') != QMessageBox.Yes:
            return
        self.mgr.tunnel.reset()
        try:
            os.remove(self.mgr.tunnel.cert)
        except OSError:
            pass
        self.step.setText('已清除。填好域名后点「一键设置」。')

    def _pick_exe(self):
        f, _ = QFileDialog.getOpenFileName(self, '选择 cloudflared.exe', '', 'cloudflared (*.exe)')
        if f:
            try:
                self.mgr.tunnel.use_local_exe(f)
                self.step.setText('已使用本地的 cloudflared。现在点「一键设置」。')
            except Exception as ex:
                self.step.setText('复制失败：%s' % ex)

    def _copy_pair(self):
        from PySide6.QtWidgets import QApplication
        QApplication.clipboard().setText(self.mgr.pair_payload())
        self.step.setText('配对信息已复制。可以通过微信/QQ 发给自己的手机，复制后在 App 里点「粘贴配对信息」。')

    def _reset_pair(self):
        if QMessageBox.question(self, '重置配对', '重置后，已经配对的手机都连不上了，需要重新扫码。继续？') != QMessageBox.Yes:
            return
        self.mgr.reset_token()
        self.main.save()
        self.refresh()

    def _pick_recv(self):
        d = QFileDialog.getExistingDirectory(self, '手机传来的文件放在哪', self.main.cfg['remote_recv_dir'])
        if d:
            d = os.path.normpath(d)
            self.main.cfg['remote_recv_dir'] = d
            self.mgr.hub.recv_dir = d
            self.recv.setText(d)
            self.main.save()

    def _open_recv(self):
        d = self.main.cfg['remote_recv_dir']
        os.makedirs(d, exist_ok=True)
        QDesktopServices.openUrl(QUrl.fromLocalFile(d))

    def _clear_done(self):
        for x in self.mgr.hub.queue_items(pending_only=False):
            if x.get('state') == 'done':
                self.mgr.hub.queue_remove(x['qid'])
        for k in [k for k, it in self._rows.items() if k.startswith('r:') or k.startswith('u:')]:
            self.list.takeItem(self.list.row(self._rows.pop(k)))
        self._fill_queue()

    def _autostart(self, on):
        try:
            autostart_set(on)
        except Exception as ex:
            self.cb_auto.blockSignals(True)
            self.cb_auto.setChecked(not on)
            self.cb_auto.blockSignals(False)
            QMessageBox.warning(self, '开机自启', '设置失败：%s' % ex)

    def _event(self, kind, d):
        if kind == 'queue_done':
            self._queue_row(d['item'])
        elif kind in ('upload_start', 'upload_progress'):
            k = 'u:' + d['uid']
            got, size = d.get('got', 0), max(1, d.get('size', 1))
            t = '← 手机传来  %s  %.1f / %.1f MB' % (d.get('name', ''), got / 1e6, size / 1e6)
            it = self._rows.get(k)
            if it is None:
                it = QListWidgetItem(t)
                self.list.insertItem(0, it)
                self._rows[k] = it
            it.setText(t)
            self.up_bar.show()
            self.up_bar.setRange(0, 1000)
            self.up_bar.setValue(int(got * 1000 / size))
        elif kind == 'received':
            self.up_bar.hide()
            name = os.path.basename(d['path'])
            for k, it in list(self._rows.items()):
                if k.startswith('u:') and name.split(' (')[0].rsplit('.', 1)[0] in it.text():
                    self.list.takeItem(self.list.row(self._rows.pop(k)))
            it = QListWidgetItem('← 已收到  %s  %.1f MB' % (name, d.get('size', 0) / 1e6))
            it.setData(Qt.UserRole, d['path'])
            self.list.insertItem(0, it)
            self._rows['r:' + d['path']] = it
