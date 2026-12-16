# -*- coding: utf-8 -*-
"""上传面板：先确认要上传哪些视频（封面列表），开始后同一个面板显示每个视频的进度和链接。"""
import os

from PySide6.QtCore import QSize, Qt, Signal, QThread, QObject, QTimer
from PySide6.QtGui import QColor, QPainter, QPainterPath, QPixmap
from PySide6.QtWidgets import (QApplication, QCheckBox, QFrame, QHBoxLayout, QLabel, QLineEdit, QProgressBar,
                               QPushButton, QScrollArea, QVBoxLayout, QWidget)

try:
    from . import data, share, applog
    from .views import badge_text
except ImportError:
    import data, share, applog
    from views import badge_text


def fmt_size(n):
    n = float(n or 0)
    if n >= 1e9:
        return '%.2f GB' % (n / 1e9)
    return '%.0f MB' % (n / 1e6)


def clip_title(c):
    head = ' '.join(b for b in (c.agent, badge_text(c)) if b)
    return ' · '.join(b for b in (head, c.map) if b) or c.name


class Thumb(QLabel):
    W, H = 160, 90

    def __init__(self, thumbs, poster):
        super().__init__()
        self.thumbs, self.poster = thumbs, poster
        self.setFixedSize(self.W, self.H)
        self.setObjectName('upThumb')
        self.refresh()

    def refresh(self):
        pm = self.thumbs.get(self.poster) if self.poster else None
        if pm is None:
            self.setText('加载中…' if self.poster else '无封面')
            self.setAlignment(Qt.AlignCenter)
            return
        dpr = self.devicePixelRatioF()
        w, h = int(self.W * dpr), int(self.H * dpr)
        src = pm.scaled(w, h, Qt.KeepAspectRatioByExpanding, Qt.SmoothTransformation)
        out = QPixmap(w, h)
        out.fill(Qt.transparent)
        p = QPainter(out)
        p.setRenderHint(QPainter.Antialiasing)
        path = QPainterPath()
        path.addRoundedRect(0, 0, w, h, 5 * dpr, 5 * dpr)
        p.setClipPath(path)
        p.drawPixmap(0, 0, src, (src.width() - w) // 2, (src.height() - h) // 2, w, h)
        p.end()
        out.setDevicePixelRatio(dpr)
        self.setPixmap(out)


class Row(QFrame):
    removeRequested = Signal(object)

    def __init__(self, page, clip, task=None):
        super().__init__()
        self.page, self.clip, self.task = page, clip, task
        self.setObjectName('upRow')
        h = QHBoxLayout(self)
        h.setContentsMargins(8, 8, 12, 8)
        h.setSpacing(14)
        self.thumb = Thumb(page.main.thumbs, clip.poster)
        h.addWidget(self.thumb)
        mid = QVBoxLayout()
        mid.setSpacing(4)
        t = QLabel(clip_title(clip))
        t.setObjectName('upTitle')
        mid.addWidget(t)
        plan = share.plan_text(clip)
        sub = '  ·  '.join(b for b in (clip.date_str, data.fmt_dur(clip.duration_s), fmt_size(clip.size),
                                       plan) if b)
        s = QLabel(sub)
        s.setObjectName('sub')
        mid.addWidget(s)
        self.status = QLabel('')
        self.status.setObjectName('upStatus')
        self.status.setTextInteractionFlags(Qt.TextSelectableByMouse)
        self.status.setWordWrap(True)
        mid.addWidget(self.status)
        self.bar = QProgressBar()
        self.bar.setRange(0, 1000)
        self.bar.setTextVisible(False)
        self.bar.setFixedHeight(4)
        mid.addWidget(self.bar)
        mid.addStretch()
        h.addLayout(mid, 1)
        self.btns = QHBoxLayout()
        self.btns.setSpacing(6)
        h.addLayout(self.btns)
        self._buttons = {}
        for key, text in (('remove', '移除'), ('copy', '复制链接'), ('retry', '重试'), ('cancel', '取消')):
            b = QPushButton(text)
            if key == 'copy':
                b.setObjectName('primary')
            b.clicked.connect(lambda _=False, k=key: self._act(k))
            self.btns.addWidget(b)
            self._buttons[key] = b
        self.update_view()

    def _act(self, k):
        m = self.page.mgr
        if k == 'remove':
            self.removeRequested.emit(self)
        elif k == 'copy' and self.task and self.task.links:
            QApplication.clipboard().setText(share.links_text(self.task.links))
            self.page.main.status.showMessage('下载链接已复制', 5000)
        elif k == 'retry' and self.task:
            m.retry(self.task)
        elif k == 'cancel' and self.task:
            m.cancel(self.task)

    def update_view(self):
        t = self.task
        show = {'remove': t is None}
        if t is None:
            cached = self.page.mgr.cached(self.clip)
            self.status.setText('之前生成过链接，会重新上传一份' if cached else '')
            self.status.setVisible(bool(cached))
            self.bar.hide()
        else:
            st = t.state
            self.bar.setVisible(st in ('encode', 'upload', 'wait'))
            self.bar.setValue(int(t.progress * 1000))
            self.bar.setProperty('phase', 'up' if st == 'upload' else 'enc')
            self.bar.style().unpolish(self.bar)
            self.bar.style().polish(self.bar)
            if st == 'done':
                self.status.setText(share.links_text(t.links))
            else:
                self.status.setText(t.detail)
            self.status.setProperty('state', st)
            self.status.style().unpolish(self.status)
            self.status.style().polish(self.status)
            self.status.show()
            show['copy'] = st == 'done'
            show['retry'] = st in ('fail', 'cancel')
            show['cancel'] = st in ('wait', 'encode', 'upload')
        for k, b in self._buttons.items():
            b.setVisible(bool(show.get(k)))


class UploadPage(QWidget):
    back = Signal()

    def __init__(self, main, mgr):
        super().__init__()
        self.main, self.mgr = main, mgr
        self.setObjectName('uploadPage')
        self.pending = []          # 确认中的 clips
        self.rows = {}             # id(task) -> Row
        self.confirm_rows = []
        lay = QVBoxLayout(self)
        lay.setContentsMargins(24, 16, 24, 16)
        lay.setSpacing(12)
        top = QHBoxLayout()
        self.h1 = QLabel('上传到蓝奏云')
        self.h1.setObjectName('h1')
        top.addWidget(self.h1)
        top.addStretch()
        b = QPushButton('← 返回视频库')
        b.clicked.connect(self.back)
        top.addWidget(b)
        lay.addLayout(top)
        self.note = QLabel('')
        self.note.setObjectName('sub')
        self.note.setWordWrap(True)
        lay.addWidget(self.note)

        self.scroll = QScrollArea()
        self.scroll.setWidgetResizable(True)
        self.scroll.setFrameShape(QFrame.NoFrame)
        self.body = QWidget()
        self.body.setObjectName('upBody')
        self.vl = QVBoxLayout(self.body)
        self.vl.setContentsMargins(0, 0, 6, 0)
        self.vl.setSpacing(8)
        self.vl.addStretch()
        self.scroll.setWidget(self.body)
        lay.addWidget(self.scroll, 1)

        # 底栏：确认时「取消 / 开始上传」，任务时「复制全部链接 / 清除已完成」
        foot = QFrame()
        foot.setObjectName('upFoot')
        fl = QHBoxLayout(foot)
        fl.setContentsMargins(14, 10, 14, 10)
        self.summary = QLabel('')
        self.summary.setObjectName('sub')
        self.summary.setWordWrap(True)
        fl.addWidget(self.summary, 1)
        self.b_cancel = QPushButton('取消')
        self.b_cancel.clicked.connect(self._cancel_confirm)
        self.b_start = QPushButton('开始上传')
        self.b_start.setObjectName('primary')
        self.b_start.clicked.connect(self._start)
        self.b_copyall = QPushButton('复制全部链接')
        self.b_copyall.clicked.connect(self._copy_all)
        self.b_clear = QPushButton('清除已完成')
        self.b_clear.clicked.connect(self._clear_done)
        for w in (self.b_copyall, self.b_clear, self.b_cancel, self.b_start):
            fl.addWidget(w)
        lay.addWidget(foot)

        mgr.changed.connect(self._task_changed)
        main.thumbs.updated.connect(self._thumb)
        self._mode('tasks')

    # ------------------------------------------------------------
    def _clear_rows(self):
        while self.vl.count() > 1:
            it = self.vl.takeAt(0)
            if it.widget():
                it.widget().deleteLater()
        self.rows, self.confirm_rows = {}, []

    def _add_row(self, row):
        self.vl.insertWidget(self.vl.count() - 1, row)

    def _mode(self, mode):
        self.mode = mode
        conf = mode == 'confirm'
        self.b_cancel.setVisible(conf)
        self.b_start.setVisible(conf)
        self.b_copyall.setVisible(not conf)
        self.b_clear.setVisible(not conf)
        self.h1.setText('确认上传' if conf else '上传任务')
        self._summary()

    def confirm(self, clips):
        """打开确认面板：列出要上传的视频（封面 + 信息 + 方案），可以逐个移除。"""
        self._clear_rows()
        self.pending = list(clips)
        for c in self.pending:
            r = Row(self, c)
            r.removeRequested.connect(self._remove_pending)
            self.confirm_rows.append(r)
            self._add_row(r)
        self._mode('confirm')
        self._login_hint()

    def _login_hint(self):
        if not self.main.cfg.get('lanzou_user') and not self.main.cfg.get('lanzou_cookie'):
            self.note.setText('还没设置蓝奏云账号：先到「设置 → 蓝奏云」填账号密码，再回来开始上传。')
            self.note.setProperty('warn', 'true')
        else:
            self.note.setText('每个视频压到 100MB 以内（按时长自动选画质），打成 zip 上传蓝奏云，拿到分享链接后自动删除本地压缩文件，原视频不动。')
            self.note.setProperty('warn', 'false')
        self.note.style().unpolish(self.note)
        self.note.style().polish(self.note)

    def _remove_pending(self, row):
        if row.clip in self.pending:
            self.pending.remove(row.clip)
        self.confirm_rows.remove(row)
        row.deleteLater()
        if not self.pending:
            self._cancel_confirm()
        else:
            self._summary()

    def _summary(self):
        if self.mode == 'confirm':
            n = len(self.pending)
            tot = sum(c.size for c in self.pending)
            self.summary.setText('共 %d 个视频，原始 %s。压缩用 %s。' % (
                n, fmt_size(tot), share.ENC_LABEL.get(share._ENCODER['name'] or '', '显卡或 CPU（开始时自动检测）')))
            self.b_start.setEnabled(n > 0)
            self.b_start.setText('开始上传（%d）' % n)
        else:
            ts = self.mgr.tasks
            done = sum(1 for t in ts if t.state == 'done')
            fail = sum(1 for t in ts if t.state == 'fail')
            run = sum(1 for t in ts if t.state in ('wait', 'encode', 'upload'))
            if not ts:
                self.summary.setText('还没有上传任务。在视频库点「上传」多选，或右键视频「生成下载链接」。')
            else:
                self.summary.setText('进行中 %d · 完成 %d · 失败 %d' % (run, done, fail))
            self.b_copyall.setEnabled(done > 0)
            self.b_clear.setEnabled(done + fail > 0 and True)

    def _cancel_confirm(self):
        self.pending = []
        self.show_tasks()
        if not self.mgr.tasks:
            self.back.emit()

    def _start(self):
        if not self.main.cfg.get('lanzou_user') and not self.main.cfg.get('lanzou_cookie'):
            self.main.goto_settings_lanzou()
            return
        clips = list(self.pending)
        self.pending = []
        self.mgr.add(clips)
        self.main.save()
        self.show_tasks()

    def show_tasks(self):
        self._clear_rows()
        self.note.setText('')
        self.note.setVisible(False)
        for t in self.mgr.tasks:
            r = Row(self, t.clip, t)
            self.rows[id(t)] = r
            self._add_row(r)
        self._mode('tasks')
        self.note.setVisible(True)
        self._login_hint() if not self.mgr.tasks else self.note.setText('压缩和上传在后台进行，可以回去继续看视频。全部完成后可以一键复制所有链接。')

    def _task_changed(self, t):
        if self.mode != 'tasks':
            return
        r = self.rows.get(id(t))
        if r is None:
            if t in self.mgr.tasks:
                r = Row(self, t.clip, t)
                self.rows[id(t)] = r
                self._add_row(r)
            else:
                return
        r.update_view()
        self._summary()

    def _thumb(self, src):
        for r in list(self.rows.values()) + self.confirm_rows:
            if r.clip.poster == src:
                r.thumb.refresh()

    def _copy_all(self):
        txt = []
        for t in self.mgr.tasks:
            if t.state == 'done':
                txt.append('%s\n%s' % (clip_title(t.clip), share.links_text(t.links)))
        if txt:
            QApplication.clipboard().setText('\n\n'.join(txt))
            self.main.status.showMessage('已复制 %d 个视频的下载链接' % len(txt), 6000)

    def _clear_done(self):
        self.mgr.clear_finished()
        self.show_tasks()


class LoginWorker(QObject):
    done = Signal(bool, str, str)     # ok, message, cookie_json

    def __init__(self, user, pwd, cookie):
        super().__init__()
        self.user, self.pwd, self.cookie = user, pwd, cookie

    def run(self):
        import json
        try:
            lz = share.Lanzou()
            if self.cookie:
                lz.set_cookie(self.cookie)
                if not lz.is_logged_in():
                    raise share.LanzouError('Cookie 无效或已过期')
            else:
                lz.login(self.user, self.pwd)
            self.done.emit(True, '登录成功', json.dumps(lz.cookie_dict()))
        except Exception as ex:
            applog.log.warning('蓝奏云登录失败：%s', ex)
            self.done.emit(False, str(ex), '')


class LanzouCard(QWidget):
    """设置页里的「蓝奏云」卡片内容。"""

    def __init__(self, main, lay):
        super().__init__()
        self.main = main
        cfg = main.cfg
        grid = QVBoxLayout()
        grid.setSpacing(8)

        def line(label, w):
            r = QHBoxLayout()
            l = QLabel(label)
            l.setFixedWidth(84)
            l.setObjectName('sub')
            r.addWidget(l)
            r.addWidget(w, 1)
            grid.addLayout(r)
        self.user = QLineEdit(cfg.get('lanzou_user', ''))
        self.user.setPlaceholderText('手机号 / 用户名')
        self.pwd = QLineEdit()
        self.pwd.setEchoMode(QLineEdit.Password)
        self.pwd.setPlaceholderText('已保存（不改就留空）' if cfg.get('lanzou_pwd') else '密码')
        self.share_pwd = QLineEdit(cfg.get('lanzou_share_pwd', ''))
        self.share_pwd.setPlaceholderText('可不填；填 2~6 位，下载时需要输入')
        self.share_pwd.setMaxLength(6)
        self.folder = QLineEdit(str(cfg.get('lanzou_folder', -1)))
        self.folder.setPlaceholderText('-1 = 根目录')
        line('账号', self.user)
        line('密码', self.pwd)
        line('提取码', self.share_pwd)
        line('文件夹 ID', self.folder)
        lay.addLayout(grid)
        row = QHBoxLayout()
        self.b_login = QPushButton('保存并登录')
        self.b_login.setObjectName('primary')
        self.b_login.clicked.connect(lambda: self._login(False))
        self.b_web = QPushButton('网页登录…')
        self.b_web.setToolTip('打开蓝奏云登录页，需要滑块验证时用这个')
        self.b_web.clicked.connect(self.web_login)
        self.b_logout = QPushButton('退出登录')
        self.b_logout.clicked.connect(self._logout)
        row.addWidget(self.b_login)
        row.addWidget(self.b_web)
        row.addWidget(self.b_logout)
        self.state = QLabel('')
        self.state.setObjectName('sub')
        self.state.setWordWrap(True)
        row.addWidget(self.state, 1)
        lay.addLayout(row)
        # 登录要滑块验证时的备用办法：浏览器里登录后复制 Cookie
        self.ck_toggle = QCheckBox('账号密码登不上？用浏览器里的 Cookie 登录')
        lay.addWidget(self.ck_toggle)
        self.ck_box = QWidget()
        cl = QVBoxLayout(self.ck_box)
        cl.setContentsMargins(0, 0, 0, 0)
        tip = QLabel('在电脑浏览器登录 pc.woozooo.com，按 F12 → 应用/存储 → Cookie，复制 phpdisk_info 和 ylogin，'
                     '按「phpdisk_info=…; ylogin=…」的格式粘贴到下面。')
        tip.setObjectName('sub')
        tip.setWordWrap(True)
        cl.addWidget(tip)
        cr = QHBoxLayout()
        self.cookie = QLineEdit()
        self.cookie.setPlaceholderText('phpdisk_info=…; ylogin=…')
        b = QPushButton('用 Cookie 登录')
        b.clicked.connect(lambda: self._login(True))
        cr.addWidget(self.cookie, 1)
        cr.addWidget(b)
        cl.addLayout(cr)
        self.ck_box.setVisible(False)
        self.ck_toggle.toggled.connect(self.ck_box.setVisible)
        lay.addWidget(self.ck_box)
        self._refresh_state()

    def _refresh_state(self):
        c = self.main.cfg
        if c.get('lanzou_cookie'):
            self.state.setText('已登录%s。Cookie 过期时会用保存的账号密码自动重新登录。' %
                               ('（%s）' % c['lanzou_user'] if c.get('lanzou_user') else ''))
        elif c.get('lanzou_user'):
            self.state.setText('已保存账号，上传时自动登录。')
        else:
            self.state.setText('密码只用 Windows 加密保存在这台电脑上。')

    def _save_fields(self):
        c = self.main.cfg
        c['lanzou_user'] = self.user.text().strip()
        if self.pwd.text():
            c['lanzou_pwd'] = share.protect(self.pwd.text())
            self.pwd.clear()
            self.pwd.setPlaceholderText('已保存（不改就留空）')
        sp = self.share_pwd.text().strip()
        c['lanzou_share_pwd'] = sp if 2 <= len(sp) <= 6 else ''
        try:
            c['lanzou_folder'] = int(self.folder.text().strip() or -1)
        except ValueError:
            c['lanzou_folder'] = -1
            self.folder.setText('-1')
        self.main.save()

    def _login(self, by_cookie):
        self._save_fields()
        c = self.main.cfg
        cookie = self.cookie.text().strip() if by_cookie else ''
        if by_cookie and not cookie:
            self.state.setText('先粘贴 Cookie')
            return
        if not by_cookie and (not c.get('lanzou_user') or not c.get('lanzou_pwd')):
            self.state.setText('请填账号和密码')
            return
        self.b_login.setEnabled(False)
        self.state.setText('登录中…')
        self._th = QThread(self)
        self._w = LoginWorker(c.get('lanzou_user', ''), share.unprotect(c.get('lanzou_pwd', '')), cookie)
        self._w.moveToThread(self._th)
        self._th.started.connect(self._w.run)
        self._w.done.connect(self._login_done)
        self._w.done.connect(self._th.quit)
        self._th.start()

    def _login_done(self, ok, msg, ck):
        self.b_login.setEnabled(True)
        if ok:
            self.main.cfg['lanzou_cookie'] = share.protect(ck)
            self.main.share_mgr._lz = None
            self.main.save()
            self.cookie.clear()
            self._refresh_state()
            self.state.setText('登录成功。' + self.state.text())
        else:
            self.state.setText('账号密码登录没成功（%s），正在打开网页登录…' % msg)
            QTimer.singleShot(200, self.web_login)

    def web_login(self):
        import json
        self._save_fields()
        ck = web_login(self.window())
        if ck:
            self.main.cfg['lanzou_cookie'] = share.protect(json.dumps(ck))
            self.main.share_mgr._lz = None
            self.main.save()
            self._refresh_state()
            self.state.setText('登录成功。' + self.state.text())
        elif ck is None and not self.main.cfg.get('lanzou_cookie'):
            self.state.setText('没有完成登录。也可以勾选下面，用浏览器里复制的 Cookie 登录。')

    def _logout(self):
        c = self.main.cfg
        for k in ('lanzou_cookie', 'lanzou_pwd'):
            c[k] = ''
        self.main.share_mgr._lz = None
        self.main.save()
        self.pwd.setPlaceholderText('密码')
        self._refresh_state()


LOGIN_URL = 'https://accounts.woozooo.com/accounts.php?action=login&ref=pc.woozooo.com'


def web_login(parent):
    """弹一个小窗打开蓝奏云登录页（滑块验证在这里手动完成），登录后自动拿 Cookie。返回 dict 或 None。"""
    from PySide6.QtCore import QUrl, QTimer
    from PySide6.QtWidgets import QDialog
    try:
        from PySide6.QtWebEngineWidgets import QWebEngineView
        from PySide6.QtWebEngineCore import QWebEngineProfile, QWebEnginePage
    except Exception as ex:
        applog.log.warning('网页登录不可用：%s', ex)
        return None
    dlg = QDialog(parent)
    dlg.setWindowTitle('登录蓝奏云')
    dlg.resize(460, 640)
    v = QVBoxLayout(dlg)
    v.setContentsMargins(0, 0, 0, 0)
    tip = QLabel('  在这里登录蓝奏云（需要滑块验证就拖一下），登录成功后窗口会自动关闭。')
    tip.setObjectName('sub')
    tip.setFixedHeight(32)
    v.addWidget(tip)
    prof = QWebEngineProfile(dlg)          # 不落盘的临时配置
    page = QWebEnginePage(prof, dlg)
    view = QWebEngineView(dlg)
    view.setPage(page)
    v.addWidget(view, 1)
    got = {}

    def added(ck):
        name = bytes(ck.name()).decode('utf-8', 'ignore')
        if name in ('phpdisk_info', 'ylogin') and 'woozooo' in ck.domain():
            got[name] = bytes(ck.value()).decode('utf-8', 'ignore')
            if 'phpdisk_info' in got and 'ylogin' in got:
                QTimer.singleShot(600, dlg.accept)
    prof.cookieStore().cookieAdded.connect(added)
    view.load(QUrl(LOGIN_URL))
    ok = dlg.exec()
    view.setPage(None)
    page.deleteLater()
    return dict(got) if ok and got.get('phpdisk_info') else None
