# -*- coding: utf-8 -*-
"""无畏契约精彩瞬间管理器 —— 主窗口。"""
import json
import os
import shutil
import subprocess
import sys
import time

from PySide6.QtCore import QByteArray, QFile, QObject, QPointF, QRectF, QSize, Qt, QThread, QTimer, Signal
from PySide6.QtGui import QAction, QColor, QFont, QKeySequence, QPainter, QShortcut
from PySide6.QtWidgets import (QAbstractItemView, QApplication, QButtonGroup, QCheckBox, QComboBox,
                               QFileDialog, QFrame, QGridLayout, QHBoxLayout, QHeaderView,
                               QLabel, QLineEdit, QListWidget, QListWidgetItem, QMainWindow, QMenu,
                               QMessageBox, QPlainTextEdit, QPushButton, QScrollArea, QSplitter,
                               QStackedWidget, QTableWidget, QTableWidgetItem, QVBoxLayout, QWidget, QStyle,
                               QStyledItemDelegate)

if __package__ in (None, ''):
    sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
    from valmoments import data
    from valmoments.player import Player, shot_dir
    from valmoments.thumbs import ThumbCache
    from valmoments.views import ClipView, badge_text
    from valmoments.flow import FlowBox, ScrollStrip
    from valmoments import applog
    from valmoments.icons import svg_pixmap, svg_icon
    from valmoments import titlebar
    from valmoments.transfer_ui import TransferManager, TransferPage
    from valmoments import agent_ui
else:
    from . import data
    from .player import Player, shot_dir
    from .thumbs import ThumbCache
    from .views import ClipView, badge_text
    from .flow import FlowBox, ScrollStrip
    from . import applog
    from .icons import svg_pixmap, svg_icon
    from . import titlebar
    from .transfer_ui import TransferManager, TransferPage
    from . import agent_ui

def remote_ffmpeg():
    from valmoments.remote import ffmpeg_path
    return ffmpeg_path()


APP_NAME = '无畏契约精彩瞬间管理器'
VERSION = '0.23'
CFG_DIR = os.path.join(os.environ.get('APPDATA') or os.path.expanduser('~'), 'ValMomentsManager')
CFG_PATH = os.path.join(CFG_DIR, 'config.json')

TYPES = [('', '全部类型'), ('multi', '多杀（三杀及以上）'), ('5', '五杀'), ('4', '四杀'), ('3', '三杀'),
         ('kill', '击杀集锦'), ('death', '死亡集锦'), ('other', '其他')]
TIMES = [('', '全部时间'), ('d0', '今天'), ('d1', '昨天'), ('r3', '最近 3 天'), ('r7', '最近 7 天'),
         ('r30', '最近 30 天')]

SORTS = [('new', '最新在前'), ('old', '最早在前'), ('kills', '几杀最多'), ('long', '时长最长'), ('big', '文件最大')]


def load_cfg():
    try:
        with open(CFG_PATH, 'r', encoding='utf-8') as f:
            c = json.load(f)
    except Exception:
        c = {}
    c.setdefault('clip_dirs', [])
    c.setdefault('replay_dirs', [])
    c.setdefault('overrides', {})
    c.setdefault('favs', [])
    c.setdefault('grid', True)
    c.setdefault('sort', 'new')
    c.setdefault('volume', 80)
    c.setdefault('autoplay', True)
    c.setdefault('auto_next', False)
    c.setdefault('native_titlebar', False)
    # v0.16 去掉了蓝奏云上传：清掉旧版留下的账号、Cookie、链接缓存和临时文件
    for k in ('share_links', 'lanzou_user', 'lanzou_pwd', 'lanzou_cookie', 'lanzou_folder', 'lanzou_share_pwd'):
        c.pop(k, None)
    local = os.path.join(os.environ.get('LOCALAPPDATA') or os.path.expanduser('~'), 'ValMomentsManager')
    for d in ('share_tmp', 'web'):
        shutil.rmtree(os.path.join(local, d), ignore_errors=True)
    return c


def save_cfg(c):
    try:
        os.makedirs(CFG_DIR, exist_ok=True)
        tmp = CFG_PATH + '.tmp'
        with open(tmp, 'w', encoding='utf-8') as f:
            json.dump(c, f, ensure_ascii=False, indent=2)
        os.replace(tmp, CFG_PATH)
    except Exception:
        pass


def reveal(path):
    if sys.platform.startswith('win'):
        subprocess.Popen(['explorer', '/select,', os.path.normpath(path)])
    else:
        subprocess.Popen(['xdg-open', os.path.dirname(path)])


# 分类图标：(Lucide 图标名, 图标色, 底座色)
NAV_ICONS = {
    'all': ('layout-grid', '#7fb0e8', '#26384c'),
    'fav': ('star', '#f5c451', '#3d3520'),
    '5': ('crown', '#f5c451', '#40361d'),
    '4': ('flame', '#ff8a5c', '#3f2c22'),
    '3': ('zap', '#4fc3ee', '#1f3642'),
    'kill': ('crosshair', '#ff6b78', '#3d2429'),
    'death': ('skull', '#b3a8cc', '#322e42'),
    'other': ('folder', '#bdbdbd', '#333333'),
    'replays': ('history', '#5ccb96', '#21382c'),
    'transfer': ('smartphone', '#7fb0e8', '#26384c'),
    'settings': ('settings', '#bdbdbd', '#333333'),
}


class NavDelegate(QStyledItemDelegate):
    """左侧导航：图标底座 + 名称靠左、数量靠右；选中是灰底 + 左侧红竖条。"""
    def paint(self, p, opt, ix):
        key = ix.data(Qt.UserRole)
        if key is None:   # 分组标题
            p.save()
            f = QFont(opt.font)
            f.setPixelSize(11)
            p.setFont(f)
            p.setPen(QColor('#9a9a9a'))
            p.drawText(opt.rect.adjusted(6, 8, 0, 0), Qt.AlignLeft | Qt.AlignVCenter, ix.data(Qt.DisplayRole))
            p.restore()
            return
        p.save()
        p.setRenderHint(QPainter.Antialiasing)
        r = opt.rect.adjusted(0, 1, 0, -1)
        sel = bool(opt.state & QStyle.State_Selected)
        hov = bool(opt.state & QStyle.State_MouseOver)
        p.setPen(Qt.NoPen)
        if sel:
            p.setBrush(QColor('#333333'))
            p.drawRoundedRect(QRectF(r), 5, 5)
            p.setBrush(QColor('#ff4655'))
            p.drawRoundedRect(QRectF(r.left(), r.top() + 9, 3, r.height() - 18), 1.5, 1.5)
        elif hov:
            p.setBrush(QColor('#2c2c2c'))
            p.drawRoundedRect(QRectF(r), 5, 5)
        name, fg, bg = NAV_ICONS.get(key, ('folder', '#bdbdbd', '#333333'))
        box = QRectF(r.left() + 10, r.center().y() - 12.5, 26, 26)
        p.setBrush(QColor(bg))
        p.drawRoundedRect(box, 6, 6)
        dpr = p.device().devicePixelRatioF() if p.device() else 1.0
        pm = svg_pixmap(name, fg, 16, dpr)
        p.drawPixmap(QPointF(box.left() + 5, box.top() + 5), pm)
        f = QFont(opt.font)
        f.setBold(sel)
        p.setFont(f)
        p.setPen(QColor('#ffffff') if sel else QColor('#e8e8e8'))
        p.drawText(r.adjusted(46, 0, -10, 0), Qt.AlignLeft | Qt.AlignVCenter, ix.data(Qt.UserRole + 1))
        n = ix.data(Qt.UserRole + 2)
        if n is not None:
            f2 = QFont(opt.font)
            f2.setPixelSize(12)
            p.setFont(f2)
            p.setPen(QColor('#9a9a9a'))
            p.drawText(r.adjusted(46, 0, -10, 0), Qt.AlignRight | Qt.AlignVCenter, str(n))
        p.restore()


class SortItem(QTableWidgetItem):
    def __init__(self, text, key):
        super().__init__(text)
        self._key = key

    def __lt__(self, other):
        ok = getattr(other, '_key', None)
        return super().__lt__(other) if ok is None else self._key < ok


# ------------------------------------------------------------------ 后台扫描
class ScanWorker(QObject):
    done = Signal(list, list, list, list)

    def __init__(self, cfg):
        super().__init__()
        self.cfg = cfg

    def run(self):
        try:
            clip_dirs = list(dict.fromkeys(data.default_clip_dirs() + self.cfg['clip_dirs']))
            replay_dirs = list(dict.fromkeys(data.default_replay_dirs() + self.cfg['replay_dirs']))
            clips = data.scan_clips(clip_dirs)
            for c in clips:
                ov = self.cfg['overrides'].get(os.path.normcase(c.path))
                if ov is not None:
                    c.kills, c.source = int(ov), 'manual'
            replays = data.scan_replays(replay_dirs, clips)
        except Exception as e:  # 扫描出错也要让界面恢复
            clips, replays, clip_dirs, replay_dirs = [], [], [], []
            data._db_cache['errors'].append('扫描出错：%s' % e)
        self.done.emit(clips, replays, clip_dirs, replay_dirs)


# ------------------------------------------------------------------ 设置页（嵌在主窗口里，不弹窗）
class DirList(QWidget):
    changed = Signal()

    def __init__(self, title, items, parent=None):
        super().__init__(parent)
        lay = QVBoxLayout(self)
        lay.setContentsMargins(0, 0, 0, 0)
        lab = QLabel(title)
        lab.setObjectName('h3')
        lay.addWidget(lab)
        row = QHBoxLayout()
        self.lst = QListWidget()
        self.lst.setObjectName('dirs')
        self.lst.addItems(items)
        self.lst.setFixedHeight(96)
        row.addWidget(self.lst, 1)
        col = QVBoxLayout()
        add, rm = QPushButton('添加文件夹'), QPushButton('移除')
        add.clicked.connect(self._add)
        rm.clicked.connect(self._rm)
        col.addWidget(add)
        col.addWidget(rm)
        col.addStretch()
        row.addLayout(col)
        lay.addLayout(row)

    def _add(self):
        d = QFileDialog.getExistingDirectory(self, '选择文件夹')
        if d:
            d = os.path.normpath(d)
            if d not in self.items():
                self.lst.addItem(d)
                self.changed.emit()

    def _rm(self):
        for i in self.lst.selectedItems():
            self.lst.takeItem(self.lst.row(i))
        self.changed.emit()

    def items(self):
        return [self.lst.item(i).text() for i in range(self.lst.count())]


class SettingsPage(QScrollArea):
    rescanRequested = Signal()
    back = Signal()

    KEYS = [('单击画面 / 空格', '暂停 / 播放'), ('双击画面 / F / Enter', '全屏'), ('Esc', '退出全屏'),
            ('← / →', '后退 / 前进 5 秒（Shift 1 秒）'), ('J / L', '后退 / 前进 10 秒'), (', / .', '逐帧'),
            ('↑ / ↓ / 滚轮', '音量'), ('M', '静音'), ('[ / ]', '减速 / 加速'), ('\\', '恢复 1 倍速'),
            ('PageUp / PageDown', '上一个 / 下一个'), ('0 ~ 9', '跳到 0% ~ 90%'), ('S', '截图'), ('A', '拉伸显示（4:3 拉满）'),
            ('R', '单个循环'), ('Ctrl + F', '搜索')]

    def __init__(self, main):
        super().__init__()
        self.main = main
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
        h = QLabel('设置')
        h.setObjectName('h1')
        top.addWidget(h)
        top.addStretch()
        b = QPushButton('← 返回视频库')
        b.clicked.connect(self.back)
        top.addWidget(b)
        lay.addLayout(top)

        # ---- 目录
        c = self._card(lay, '视频目录', '自动找到的目录不用设置。导出、剪辑过的视频放在别的地方时，把它所在的文件夹手动加进来。')
        lab = QLabel('自动找到')
        lab.setObjectName('h3')
        c.addWidget(lab)
        self.auto = QListWidget()
        self.auto.setObjectName('dirs')
        self.auto.setFixedHeight(96)
        self.auto.setSelectionMode(QAbstractItemView.NoSelection)
        c.addWidget(self.auto)
        self.clip_dirs = DirList('手动添加的精彩瞬间目录', main.cfg['clip_dirs'])
        self.rep_dirs = DirList('手动添加的对局回放目录（.vrf）', main.cfg['replay_dirs'])
        for w in (self.clip_dirs, self.rep_dirs):
            w.changed.connect(self._dirs_changed)
            c.addWidget(w)
        row = QHBoxLayout()
        self.btn_rescan = QPushButton('重新扫描')
        self.btn_rescan.setObjectName('primary')
        self.btn_rescan.clicked.connect(self.rescanRequested)
        row.addWidget(self.btn_rescan)
        row.addStretch()
        c.addLayout(row)

        # ---- 播放
        c = self._card(lay, '播放')
        self.cb_autoplay = QCheckBox('在列表里选中视频后自动开始播放')
        self.cb_autoplay.setChecked(main.cfg['autoplay'])
        self.cb_autoplay.toggled.connect(lambda v: self._set('autoplay', v))
        self.cb_autonext = QCheckBox('默认打开「连播」（播完自动播下一个）')
        self.cb_autonext.setChecked(main.cfg['auto_next'])
        self.cb_autonext.toggled.connect(lambda v: (self._set('auto_next', v), main.player.btn_auto.setChecked(v)))
        c.addWidget(self.cb_autoplay)
        c.addWidget(self.cb_autonext)
        self.cb_native = QCheckBox('使用系统标题栏（重启软件后生效，自绘标题栏有问题时再用）')
        self.cb_native.setChecked(bool(main.cfg.get('native_titlebar')))
        self.cb_native.toggled.connect(lambda v: self._set('native_titlebar', v))
        c.addWidget(self.cb_native)
        row = QHBoxLayout()
        b1 = QPushButton('打开截图文件夹')
        b1.clicked.connect(lambda: (os.makedirs(shot_dir(), exist_ok=True), open_dir(shot_dir())))
        row.addWidget(b1)
        row.addStretch()
        c.addLayout(row)

        # ---- 维护助手
        c = self._card(lay, '维护助手', '窗口里的红色悬浮按钮（默认在视频列表右下角）。基于开源智能体 pi，帮你体检、排查手机互传和转码问题、清缓存。'
                                    '按钮可以拖到窗口里任意位置；面板右上角的 × 只关面板。')
        self.cb_agent = QCheckBox('显示维护助手悬浮按钮')
        self.cb_agent.setChecked(bool(main.cfg.get('agent_fab', True)))
        c.addWidget(self.cb_agent)
        row = QHBoxLayout()
        self.b_agent_open = QPushButton('打开助手')
        self.b_agent_model = QPushButton('模型设置…')
        row.addWidget(self.b_agent_open)
        row.addWidget(self.b_agent_model)
        row.addStretch()
        c.addLayout(row)

        # ---- 快捷键
        c = self._card(lay, '快捷键')
        grid = QGridLayout()
        grid.setHorizontalSpacing(14)
        grid.setVerticalSpacing(8)
        half = (len(self.KEYS) + 1) // 2
        for n, (k, d) in enumerate(self.KEYS):
            r, col = n % half, (n // half) * 2
            kl = QLabel(k)
            kl.setObjectName('kbd')
            dl = QLabel(d)
            dl.setObjectName('sub')
            grid.addWidget(kl, r, col, Qt.AlignLeft)
            grid.addWidget(dl, r, col + 1)
        grid.setColumnStretch(1, 1)
        grid.setColumnStretch(3, 1)
        c.addLayout(grid)

        # ---- 日志
        c = self._card(lay, '日志', '扫描结果、播放出错等会自动记到日志里，一天一个文件，保留 30 天。遇到问题时把日志导出发给 Hark。')
        self.log_path = QLabel(applog.log_dir())
        self.log_path.setObjectName('mono')
        self.log_path.setTextInteractionFlags(Qt.TextSelectableByMouse)
        self.log_path.setWordWrap(True)
        c.addWidget(self.log_path)
        row = QHBoxLayout()
        b_open = QPushButton('打开日志文件夹')
        b_open.clicked.connect(lambda: open_dir(applog.log_dir()))
        b_exp = QPushButton('导出日志…')
        b_exp.clicked.connect(self._export_log)
        row.addWidget(b_open)
        row.addWidget(b_exp)
        row.addStretch()
        c.addLayout(row)

        # ---- 关于
        c = self._card(lay, '关于')
        ab = QLabel('%s  v%s\n收藏和设置保存在 %s，覆盖安装新版本不会丢。' % (APP_NAME, VERSION, CFG_DIR))
        ab.setObjectName('sub')
        ab.setWordWrap(True)
        ab.setTextInteractionFlags(Qt.TextSelectableByMouse)
        c.addWidget(ab)
        lay.addStretch()

    def bind_agent(self, dock):
        self.cb_agent.toggled.connect(lambda v: (dock.set_enabled(v), self.main.save()))
        self.b_agent_open.clicked.connect(lambda: (self.cb_agent.setChecked(True), dock.open()))

        def model():
            self.cb_agent.setChecked(True)
            dock.open()
            if dock.ctrl.installed():
                dock.panel.open_settings()
        self.b_agent_model.clicked.connect(model)

    def _card(self, parent_lay, title, desc=''):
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

    def _export_log(self):
        start = os.path.join(os.path.expanduser('~'), 'Desktop', applog.export_name())
        p, _ = QFileDialog.getSaveFileName(self, '导出日志', start, '日志 (*.log *.txt)')
        if not p:
            return
        try:
            n = applog.export(p)
            self.main.status.showMessage('已导出最近 %d 天的日志：%s' % (n, p), 8000)
            open_dir(os.path.dirname(p))
        except Exception as ex:
            applog.log.exception('导出日志失败')
            self.main.status.showMessage('导出失败：%s' % ex, 8000)

    def _h2(self, t):
        l = QLabel(t)
        l.setObjectName('h2')
        return l

    def _set(self, k, v):
        self.main.cfg[k] = v
        save_cfg(self.main.cfg)

    def _dirs_changed(self):
        self.main.cfg['clip_dirs'] = self.clip_dirs.items()
        self.main.cfg['replay_dirs'] = self.rep_dirs.items()
        save_cfg(self.main.cfg)
        self.rescanRequested.emit()

    def refresh(self, auto_clip, auto_replay, scanning=False):
        self.auto.clear()
        for d in auto_clip:
            self.auto.addItem('精彩瞬间    ' + d)
        for d in auto_replay:
            self.auto.addItem('对局回放    ' + d)
        if not auto_clip and not auto_replay:
            self.auto.addItem('（没有自动找到，请在下面手动添加）')
        self.btn_rescan.setEnabled(not scanning)
        self.btn_rescan.setText('扫描中…' if scanning else '重新扫描')


class _FullscreenHost(QWidget):
    """铺满屏幕的无边框黑底窗口，全屏时临时装下播放器。"""

    def __init__(self, owner):
        super().__init__(None, Qt.Window | Qt.FramelessWindowHint)
        self._owner = owner
        self.setWindowTitle(owner.windowTitle())
        self.setWindowIcon(owner.windowIcon())
        self.setStyleSheet(owner.styleSheet())
        self.setAttribute(Qt.WA_StyledBackground, True)
        self.setObjectName('fsHost')
        self.setStyleSheet((owner.styleSheet() or '') + ' QWidget#fsHost { background:#000; }')
        lay = QVBoxLayout(self)
        lay.setContentsMargins(0, 0, 0, 0)
        lay.setSpacing(0)

    def closeEvent(self, e):
        if self._owner.player.is_fullscreen():
            e.ignore()
            self._owner.player.set_fullscreen(False)
        else:
            e.accept()


def _shrinkable(cb):
    """下拉框按内容定宽：文字永远显示完整；放不下时整个控件换到下一行（见 flow.py）。"""
    cb.setSizeAdjustPolicy(QComboBox.AdjustToContents)
    cb.setMinimumWidth(96)
    cb.view().setMinimumWidth(170)


def open_dir(d):
    if sys.platform.startswith('win'):
        os.startfile(d)
    else:
        subprocess.Popen(['xdg-open', d])


# ------------------------------------------------------------------ 主窗口
class Main(QMainWindow):
    def __init__(self):
        super().__init__()
        self.setWindowTitle(APP_NAME)
        self.setWindowIcon(titlebar.app_icon())
        self.setObjectName('mainWin')
        self.resize(1500, 880)
        self.setMinimumSize(880, 600)
        self.cfg = load_cfg()
        self.custom_title = not self.cfg.get('native_titlebar')
        if self.custom_title:
            self.setWindowFlags(self.windowFlags() | Qt.FramelessWindowHint)
        self.favs = set(self.cfg['favs'])
        self.clips, self.replays, self.visible = [], [], []
        self.auto_clip_dirs, self.auto_replay_dirs = [], []
        self.category = 'all'
        self.only_match = ''
        self._thread = None
        self._rescan_again = False
        self._current = None

        self.thumbs = ThumbCache(self)
        self.thumbs.updated.connect(self._thumb_ready)

        # ---------------- 左侧导航
        self.btn_scan = QPushButton('重新扫描')
        self.btn_scan.setToolTip('F5')
        self.btn_scan.clicked.connect(self.rescan)
        side = QFrame()
        side.setObjectName('side')
        side.setFixedWidth(196)
        sl = QVBoxLayout(side)
        sl.setContentsMargins(10, 14, 10, 12)
        logo = QWidget()
        lg = QHBoxLayout(logo)
        lg.setContentsMargins(4, 0, 0, 0)
        lg.setSpacing(10)
        mark = QLabel('V')
        mark.setObjectName('logoMark')
        mark.setAlignment(Qt.AlignCenter)
        mark.setFixedSize(28, 28)
        name_l = QLabel('精彩瞬间管理器')
        name_l.setObjectName('logo')
        lg.addWidget(mark)
        lg.addWidget(name_l, 1)
        if self.custom_title:
            logo.hide()      # Logo 放到标题栏里
            sl.setContentsMargins(10, 4, 10, 12)
        else:
            sl.addWidget(logo)
            sl.addSpacing(8)
        self.nav = QListWidget()
        self.nav.setObjectName('nav')
        self.nav.setFocusPolicy(Qt.NoFocus)
        self.nav.setItemDelegate(NavDelegate(self.nav))
        self.nav.setMouseTracking(True)
        self._nav_items = {}
        self._add_nav_header('精彩瞬间')
        for key, label in data.CATEGORIES:
            self._add_nav(key, label)
        self._add_nav_header('游戏数据')
        self._add_nav('replays', '对局回放')
        self._add_nav_header('其他')
        self._add_nav('transfer', '手机互传')
        self._add_nav('settings', '设置')
        self.nav.currentItemChanged.connect(self._nav_changed)
        sl.addWidget(self.nav, 1)
        sep = QFrame()
        sep.setObjectName('sep')
        sep.setFixedHeight(1)
        sl.addWidget(sep)
        sl.addSpacing(10)
        self.btn_scan.setObjectName('scan')
        self.btn_scan.setMinimumHeight(34)
        sl.addWidget(self.btn_scan)
        sl.addSpacing(6)
        self.side_info = QLabel('')
        self.side_info.setObjectName('sideInfo')
        self.side_info.setWordWrap(True)
        sl.addWidget(self.side_info)
        self.side = side

        # ---------------- 顶栏
        self.page_title = QLabel('全部')
        self.page_title.setObjectName('pageTitle')
        self.page_title.setContentsMargins(14, 12, 12, 0)
        top = QHBoxLayout()
        top.setContentsMargins(12, 8, 12, 6)
        top.setSpacing(8)
        self.search = QLineEdit()
        self.search.setObjectName('search')
        self.search.setPlaceholderText('搜索英雄、地图、类型、文件名')
        self.search.setClearButtonEnabled(True)
        from PySide6.QtGui import QIcon
        self.search.addAction(QIcon(ui_icon('search.svg')), QLineEdit.LeadingPosition)
        self.search.setMinimumWidth(200)
        self._search_timer = QTimer(self, singleShot=True, interval=220)
        self._search_timer.timeout.connect(self.apply_filters)
        self.search.textChanged.connect(lambda *_: self._search_timer.start())
        self.cb_agent = self._combo('全部英雄')
        self.cb_map = self._combo('全部地图')
        self.cb_result = self._combo('胜负不限', ['只看胜利', '只看失败'])
        self.cb_type = QComboBox()
        for k, label in TYPES:
            self.cb_type.addItem(label, k)
        _shrinkable(self.cb_type)
        self.cb_type.setToolTip('按几杀 / 集锦类型筛选')
        self.cb_type.currentIndexChanged.connect(self.apply_filters)
        self.cb_time = QComboBox()
        _shrinkable(self.cb_time)
        self.cb_time.setToolTip('按日期筛选')
        self._fill_times([])
        self.cb_time.currentIndexChanged.connect(self.apply_filters)
        self.search.setMinimumWidth(120)
        self.cb_sort = QComboBox()
        for k, label in SORTS:
            self.cb_sort.addItem(label, k)
        self.cb_sort.setCurrentIndex(max(0, [k for k, _ in SORTS].index(self.cfg['sort'])
                                         if self.cfg['sort'] in [k for k, _ in SORTS] else 0))
        self.cb_sort.currentIndexChanged.connect(self._sort_changed)
        _shrinkable(self.cb_sort)
        self.btn_grid = QPushButton('卡片')
        self.btn_list = QPushButton('列表')
        vg = QButtonGroup(self)
        for b in (self.btn_grid, self.btn_list):
            b.setCheckable(True)
            b.setObjectName('seg')
            vg.addButton(b)
        (self.btn_grid if self.cfg['grid'] else self.btn_list).setChecked(True)
        self.btn_grid.clicked.connect(lambda: self._set_grid(True))
        self.btn_list.clicked.connect(lambda: self._set_grid(False))
        top.addWidget(self.search, 1)
        top.addSpacing(6)
        lab = QLabel('排序')
        lab.setObjectName('sub')
        top.addWidget(lab)
        top.addWidget(self.cb_sort)
        top.addSpacing(4)
        seg = QWidget()
        seg.setObjectName('segBox')
        seg.setAttribute(Qt.WA_StyledBackground, True)
        sgl = QHBoxLayout(seg)
        sgl.setContentsMargins(2, 2, 2, 2)
        sgl.setSpacing(2)
        sgl.addWidget(self.btn_grid)
        sgl.addWidget(self.btn_list)
        top.addWidget(seg)
        # 筛选：固定一行。放不下时不换行也不挤，左右滑动（滚轮 / 两端箭头），拖播放器时这一行不动
        self.filter_box = ScrollStrip(margins=(12, 0, 12, 6), spacing=8)
        frow = self.filter_box
        for w in (self.cb_type, self.cb_time, self.cb_agent, self.cb_map, self.cb_result):
            frow.addWidget(w)
        self.btn_reset = QPushButton('清除筛选')
        self.btn_reset.setObjectName('link')
        self.btn_reset.setCursor(Qt.PointingHandCursor)
        self.btn_reset.clicked.connect(self._reset_filters)
        self.btn_reset.hide()
        frow.addWidget(self.btn_reset)

        # 只看某场的提示条
        self.match_bar = QWidget()
        mb = QHBoxLayout(self.match_bar)
        mb.setContentsMargins(14, 0, 12, 4)
        self.match_lbl = QLabel('')
        self.match_lbl.setObjectName('sub')
        x = QPushButton('显示全部')
        x.setObjectName('chip')
        x.clicked.connect(lambda: self._only_match(''))
        mb.addWidget(self.match_lbl)
        mb.addWidget(x)
        mb.addStretch()
        self.match_bar.hide()

        # ---------------- 视频墙
        self.view = ClipView(self.thumbs)
        self.view.model_.favs = self.favs
        self.view.set_grid(self.cfg['grid'])
        self.view.selectionModel().currentChanged.connect(lambda *_: self._sel_timer.start())
        self.view.doubleClicked.connect(lambda *_: self.player.toggle_fullscreen())
        self.view.setContextMenuPolicy(Qt.CustomContextMenu)
        self.view.customContextMenuRequested.connect(self.clip_menu)
        self._sel_timer = QTimer(self, singleShot=True, interval=180)   # 键盘快速翻时不每个都去开视频
        self._sel_timer.timeout.connect(self._sel_fired)
        self.view.clicked.connect(self._clicked)

        self.empty = QLabel('')
        self.empty.setObjectName('empty')
        self.empty.setAlignment(Qt.AlignCenter)
        self.empty.setWordWrap(True)

        # ---------------- 对局回放页
        rep_page = QWidget()
        rl = QVBoxLayout(rep_page)
        rl.setContentsMargins(12, 0, 12, 8)
        note = QLabel('对局回放是 .vrf 游戏数据文件，不是视频，只能在游戏客户端「生涯 → 对战记录」里观看，'
                      '游戏更新版本后会失效。「本场多杀」来自同一场的无畏时刻记录，双击一行可查看这场的精彩瞬间。')
        note.setWordWrap(True)
        note.setObjectName('note')
        rl.addWidget(note)
        self.rtable = QTableWidget(0, 6)
        self.rtable.setHorizontalHeaderLabels(['日期', '英雄', '地图', '本场多杀', '大小', '对局 ID'])
        self.rtable.setSelectionBehavior(QAbstractItemView.SelectRows)
        self.rtable.setSelectionMode(QAbstractItemView.SingleSelection)
        self.rtable.setEditTriggers(QAbstractItemView.NoEditTriggers)
        self.rtable.verticalHeader().setVisible(False)
        self.rtable.verticalHeader().setDefaultSectionSize(40)
        self.rtable.setShowGrid(False)
        self.rtable.setAlternatingRowColors(True)
        h = self.rtable.horizontalHeader()
        h.setSectionResizeMode(QHeaderView.ResizeToContents)
        h.setSectionResizeMode(5, QHeaderView.Stretch)
        h.setDefaultAlignment(Qt.AlignLeft | Qt.AlignVCenter)
        self.rtable.setContextMenuPolicy(Qt.CustomContextMenu)
        self.rtable.customContextMenuRequested.connect(self.replay_menu)
        self.rtable.itemDoubleClicked.connect(lambda *_: self._replay_clips())
        rl.addWidget(self.rtable)

        self.center_stack = QStackedWidget()
        self.center_stack.addWidget(self.view)
        self.center_stack.addWidget(self.empty)
        self.center_stack.addWidget(rep_page)

        center = QWidget()
        cl = QVBoxLayout(center)
        cl.setContentsMargins(0, 0, 0, 0)
        cl.setSpacing(0)
        cl.addWidget(self.page_title)
        cl.addLayout(top)
        cl.addWidget(self.filter_box)
        cl.addWidget(self.match_bar)
        cl.addWidget(self.center_stack, 1)

        # ---------------- 播放器
        self.player = Player(self)
        self.player.vol.setValue(int(self.cfg.get('volume', 80)))
        self.player.volumeChanged.connect(self._vol_changed)
        self.player.btn_auto.setChecked(bool(self.cfg.get('auto_next')))
        self.player.set_stretch(bool(self.cfg.get('stretch', False)))
        self.player.stretchChanged.connect(lambda v: (self.cfg.__setitem__('stretch', bool(v)), save_cfg(self.cfg)))
        self.player.videoSize.connect(self._real_size)
        self.player.fullscreenRequested.connect(self._fullscreen)
        self.player.message.connect(lambda t: (self.status.showMessage(t, 8000), applog.log.info('播放器：%s', t)))
        self._fs_state = None
        self._fs_host = None
        self.player.prevClip.connect(lambda: self._move(-1))
        self.player.nextClip.connect(lambda: self._move(1))
        self.player.pickClip.connect(self._pick)
        self.player.favToggled.connect(lambda: self._current and self.toggle_fav(self._current))

        self.split = QSplitter(Qt.Horizontal)
        self.split.addWidget(center)
        self.split.addWidget(self.player)
        self.split.setStretchFactor(0, 3)
        self.split.setStretchFactor(1, 2)
        self.split.setSizes([820, 560])
        self.split.setChildrenCollapsible(False)
        self.split.setHandleWidth(6)
        center.setMinimumWidth(480)
        self.player.setMinimumWidth(380)

        self.settings = SettingsPage(self)
        self.settings.rescanRequested.connect(self.rescan)
        self.settings.back.connect(lambda: self.nav.setCurrentItem(self._nav_items['all']))
        self.root_stack = QStackedWidget()
        self.root_stack.addWidget(self.split)
        self.root_stack.addWidget(self.settings)
        self.tray = None
        self._quitting = False
        self.transfer = TransferManager(self)
        self.transfer.hub.version = VERSION
        self.transfer.event.connect(self._transfer_event)
        self.transfer_page = TransferPage(self, self.transfer)
        self.transfer_page.back.connect(lambda: self.nav.setCurrentItem(self._nav_items['all']))
        self.root_stack.addWidget(self.transfer_page)

        # 窗口较窄时：列表占满，点视频进单独的播放页（避免播放器挤在旁边出现黑线、错位）
        self._compact = False
        self._pholder = QWidget()
        self.player_page = QWidget()
        pv = QVBoxLayout(self.player_page)
        pv.setContentsMargins(12, 10, 12, 10)
        pv.setSpacing(8)
        bar = QHBoxLayout()
        b = QPushButton('← 返回列表')
        b.setToolTip('Esc')
        b.clicked.connect(self._close_player_page)
        bar.addWidget(b)
        bar.addStretch()
        pv.addLayout(bar)
        self.page_lay = pv
        self.root_stack.addWidget(self.player_page)
        sc = QShortcut(QKeySequence(Qt.Key_Escape), self.player_page)
        sc.setContext(Qt.WidgetWithChildrenShortcut)
        sc.activated.connect(self._close_player_page)

        root = QWidget()
        rlay = QHBoxLayout(root)
        rlay.setContentsMargins(0, 0, 0, 0)
        rlay.setSpacing(0)
        rlay.addWidget(side)
        rlay.addWidget(self.root_stack, 1)
        self.setCentralWidget(root)
        self.title_bar = None
        if self.custom_title:
            self.title_bar = titlebar.TitleBar(self, '精彩瞬间管理器', side.width())
            self.setMenuWidget(self.title_bar)
            self._edge = titlebar.EdgeResizer(self)
            self._sync_frame()
        self.status = self.statusBar()
        self.center = center

        QShortcut(QKeySequence('F5'), self, self.rescan)
        QShortcut(QKeySequence('Ctrl+F'), self, lambda: (self.search.setFocus(), self.search.selectAll()))
        QShortcut(QKeySequence('Delete'), self, lambda: self._current and self.trash(self._current))

        self._restore_geometry()
        self.nav.setCurrentItem(self._nav_items['all'])
        if self.transfer.on:
            QTimer.singleShot(300, self.transfer.start)
            QTimer.singleShot(0, self.update_tray)
        self._show_empty('正在扫描视频…')
        QTimer.singleShot(0, self.rescan)

        # 维护助手（悬浮按钮 + 面板）
        self.VERSION = VERSION
        self.CFG_PATH = CFG_PATH
        self.agent = agent_ui.AgentDock(self)
        self.settings.bind_agent(self.agent)

    # ------------------------------------------------------------ 构件
    def _add_nav_header(self, text):
        it = QListWidgetItem(text)
        it.setFlags(Qt.NoItemFlags)
        it.setForeground(QColor('#9a9a9a'))
        f = it.font()
        f.setPointSizeF(max(7.0, f.pointSizeF() - 1))
        it.setFont(f)
        it.setSizeHint(QSize(0, 30))
        self.nav.addItem(it)

    def _add_nav(self, key, label):
        it = QListWidgetItem(label)
        it.setData(Qt.UserRole, key)
        it.setData(Qt.UserRole + 1, label)
        it.setSizeHint(QSize(0, 38))
        self.nav.addItem(it)
        self._nav_items[key] = it

    def _combo(self, first, items=()):
        cb = QComboBox()
        cb.addItem(first, '')
        for i in items:
            cb.addItem(i, i)
        _shrinkable(cb)
        cb.currentIndexChanged.connect(self.apply_filters)
        return cb

    def _filter_combos(self):
        return (self.cb_type, self.cb_time, self.cb_agent, self.cb_map, self.cb_result)

    def _mark_filters(self):
        """选了条件的下拉框高亮，并显示「清除筛选」。"""
        any_on = False
        for cb in self._filter_combos():
            on = cb.currentIndex() > 0
            any_on = any_on or on
            if cb.property('active') != on:
                cb.setProperty('active', on)
                cb.style().unpolish(cb)
                cb.style().polish(cb)
        self.btn_reset.setVisible(any_on)

    def _reset_filters(self):
        for cb in self._filter_combos():
            cb.blockSignals(True)
            cb.setCurrentIndex(0)
            cb.blockSignals(False)
        self.apply_filters()

    def _fill_combo(self, cb, values):
        cur = cb.currentData()
        cb.blockSignals(True)
        first = cb.itemText(0)
        cb.clear()
        cb.addItem(first, '')
        for v in values:
            cb.addItem(v, v)
        i = cb.findData(cur)
        cb.setCurrentIndex(i if i >= 0 else 0)
        cb.blockSignals(False)

    def _show_empty(self, text):
        self.empty.setText(text)
        self.center_stack.setCurrentWidget(self.empty)

    # ------------------------------------------------------------ 扫描
    def rescan(self):
        if self._thread is not None and self._thread.isRunning():
            self._rescan_again = True
            return
        self.btn_scan.setEnabled(False)
        self.btn_scan.setText('扫描中…')
        self.settings.refresh(self.auto_clip_dirs, self.auto_replay_dirs, scanning=True)
        self.status.showMessage('正在扫描…')
        self._thread = QThread(self)
        self._worker = ScanWorker(json.loads(json.dumps(self.cfg)))
        self._worker.moveToThread(self._thread)
        self._thread.started.connect(self._worker.run)
        self._worker.done.connect(self._scanned)
        self._worker.done.connect(self._thread.quit)
        self._thread.start()

    def _scanned(self, clips, replays, clip_dirs, replay_dirs):
        self.btn_scan.setEnabled(True)
        self.btn_scan.setText('重新扫描')
        self.clips, self.replays = clips, replays
        self.transfer.set_clips(clips)
        self.auto_clip_dirs = [d for d in clip_dirs if d not in self.cfg['clip_dirs']]
        self.auto_replay_dirs = [d for d in replay_dirs if d not in self.cfg['replay_dirs']]
        self._fill_combo(self.cb_agent, self._by_count(c.agent for c in clips))
        self._fill_combo(self.cb_map, self._by_count(c.map for c in clips))
        self._fill_times(clips)
        self.apply_filters()
        self.settings.refresh(self.auto_clip_dirs, self.auto_replay_dirs)
        self.render_replays()
        n_db = sum(1 for c in clips if c.source in ('db', 'manual'))
        total = sum(c.size for c in clips)
        self.side_info.setText('上次扫描：%s\n共 %d 个视频，占用 %s\n%d 个对局回放' % (
            time.strftime('%H:%M'), len(clips), data.fmt_size(total), len(replays)))
        msg = '共 %d 个精彩瞬间（%d 个带对局信息）· %d 个对局回放' % (len(clips), n_db, len(replays))
        if not clip_dirs:
            msg += ' · 没找到视频目录，请到「设置」里添加'
        elif data.db_errors() and not n_db:
            msg += ' · 无畏时刻记录读取失败，已按文件名识别'
        self.status.showMessage(msg)
        applog.log.info('扫描完成：%s\n%s', msg, data.report_text())
        if self._rescan_again:
            self._rescan_again = False
            QTimer.singleShot(0, self.rescan)

    @staticmethod
    def _by_count(values):
        cnt = {}
        for v in values:
            if v:
                cnt[v] = cnt.get(v, 0) + 1
        return [k for k, _ in sorted(cnt.items(), key=lambda kv: -kv[1])]

    # ------------------------------------------------------------ 筛选
    def _nav_changed(self, cur, _prev):
        if cur is None:
            return
        key = cur.data(Qt.UserRole)
        if key is None:
            return
        if key == 'transfer':
            self.root_stack.setCurrentWidget(self.transfer_page)
            self.transfer_page.refresh()
            return
        if key == 'settings':
            self.player.pause()
            self.root_stack.setCurrentWidget(self.settings)
            self.settings.refresh(self.auto_clip_dirs, self.auto_replay_dirs,
                                  scanning=self._thread is not None and self._thread.isRunning())
            return
        self.root_stack.setCurrentWidget(self.split)
        self.category = key
        self.page_title.setText(cur.data(Qt.UserRole + 1) or '')
        if key == 'replays':
            self.center_stack.setCurrentIndex(2)
            for w in (self.cb_type, self.cb_time, self.cb_agent, self.cb_map, self.cb_result, self.cb_sort,
                      self.btn_grid, self.btn_list):
                w.setEnabled(False)
            self.match_bar.hide()
            return
        for w in (self.cb_type, self.cb_time, self.cb_agent, self.cb_map, self.cb_result, self.cb_sort,
                  self.btn_grid, self.btn_list):
            w.setEnabled(True)
        self.apply_filters()

    def _match_cat(self, c, cat):
        if cat == 'all':
            return True
        if cat == 'fav':
            return c.path in self.favs
        return c.category == cat

    def apply_filters(self, *_):
        q = self.search.text().strip().lower()
        agent, mp, res = self.cb_agent.currentData(), self.cb_map.currentData(), self.cb_result.currentData()
        typ = self.cb_type.currentData()
        t_lo, t_hi = self._time_range(self.cb_time.currentData())
        self._mark_filters()
        base = []
        for c in self.clips:
            if typ == 'multi' and c.kills < 3:
                continue
            if typ and typ != 'multi' and c.category != typ:
                continue
            if t_lo is not None and not (t_lo <= c.time_ms < t_hi):
                continue
            if self.only_match and c.match_id != self.only_match:
                continue
            if agent and c.agent != agent:
                continue
            if mp and c.map != mp:
                continue
            if res == '只看胜利' and c.won is not True:
                continue
            if res == '只看失败' and c.won is not False:
                continue
            if q and q not in ('%s %s %s %s %s %s %s' % (c.name, c.agent, c.map, c.type_name, c.mode, c.date_str,
                                                       data.KILL_LABELS.get(c.kills, ''))).lower():
                continue
            base.append(c)
        # 左侧数量跟着其他筛选条件走
        for key, label in data.CATEGORIES:
            n = sum(1 for c in base if self._match_cat(c, key))
            self._nav_items[key].setData(Qt.UserRole + 2, n)
        self._nav_items['replays'].setData(Qt.UserRole + 2, len(self.replays))

        if self.category == 'replays':
            return
        rows = [c for c in base if self._match_cat(c, self.category)]
        sort = self.cb_sort.currentData()
        if sort == 'old':
            rows.sort(key=lambda c: c.time_ms)
        elif sort == 'kills':
            rows.sort(key=lambda c: (c.kills, c.time_ms), reverse=True)
        elif sort == 'long':
            rows.sort(key=lambda c: c.duration_s, reverse=True)
        elif sort == 'big':
            rows.sort(key=lambda c: c.size, reverse=True)
        else:
            rows.sort(key=lambda c: c.time_ms, reverse=True)
        self.visible = rows
        self.view.model_.set_items(rows)
        if rows:
            self.center_stack.setCurrentWidget(self.view)
            if self._current is not None:
                self.view.blockSignals(True)
                r = self.view.model_.row_of(self._current.path)
                if r >= 0:
                    self.view.selectionModel().blockSignals(True)
                    self.view.setCurrentIndex(self.view.model_.index(r))
                    self.view.selectionModel().blockSignals(False)
                self.view.blockSignals(False)
        elif not self.clips:
            if self._thread is not None and self._thread.isRunning():
                self._show_empty('正在扫描视频…')
            else:
                self._show_empty('没有找到精彩瞬间视频\n\n确认在游戏里用「无畏时刻」录过视频，\n'
                                 '或者点右上角「目录设置」手动添加视频所在的文件夹。')
        else:
            self._show_empty('没有符合条件的视频')
        if self.only_match:
            self.match_lbl.setText('只看这一场：%d 个视频' % len(rows))
            self.match_bar.show()
        else:
            self.match_bar.hide()

    def _fill_times(self, clips):
        cur = self.cb_time.currentData()
        self.cb_time.blockSignals(True)
        self.cb_time.clear()
        for k, label in TIMES:
            self.cb_time.addItem(label, k)
        days = {}
        for c in clips:
            if c.time_ms:
                days[c.day_str] = days.get(c.day_str, 0) + 1
        if days:
            self.cb_time.insertSeparator(self.cb_time.count())
            for d in sorted(days, reverse=True):
                self.cb_time.addItem('%s（%d）' % (d, days[d]), 'day:' + d)
        i = self.cb_time.findData(cur)
        self.cb_time.setCurrentIndex(i if i >= 0 else 0)
        self.cb_time.blockSignals(False)

    @staticmethod
    def _time_range(key):
        if not key:
            return None, None
        lt = time.localtime()
        today0 = time.mktime((lt.tm_year, lt.tm_mon, lt.tm_mday, 0, 0, 0, 0, 0, -1)) * 1000
        day = 86400000
        if key.startswith('day:'):
            t0 = time.mktime(time.strptime(key[4:], '%Y-%m-%d')) * 1000
            return t0, t0 + day
        if key == 'd0':
            return today0, today0 + day
        if key == 'd1':
            return today0 - day, today0
        n = int(key[1:])
        return today0 - (n - 1) * day, today0 + day

    def _sort_changed(self, *_):
        self.cfg['sort'] = self.cb_sort.currentData()
        save_cfg(self.cfg)
        self.apply_filters()

    def _set_grid(self, on):
        self.cfg['grid'] = on
        save_cfg(self.cfg)
        self.view.set_grid(on)
        if self._current:
            self.view.select_path(self._current.path)

    def _only_match(self, mid):
        self.only_match = mid
        if mid and self.category == 'replays':
            self.nav.setCurrentItem(self._nav_items['all'])
        self.apply_filters()

    # ------------------------------------------------------------ 播放
    def _open_current(self):
        c = self.view.current_clip()
        if c is None or (self._current is not None and self._current.path == c.path):
            return
        self._open(c)

    def _open(self, c, autoplay=None):
        if autoplay is None:
            autoplay = bool(self.cfg.get('autoplay', True)) or self.player.is_fullscreen()
        self._current = c
        bits = [badge_text(c), c.agent, c.map]
        title = '  ·  '.join(b for b in bits if b) or c.name
        self.player.load(c.path, title, self._info_html(c), self.thumbs.get(c.poster), autoplay)
        self.player.set_fav(c.path in self.favs)
        same = [x for x in self.clips if c.match_id and x.match_id == c.match_id]
        same.sort(key=lambda x: (-x.kills, x.type_name, x.name))
        self.player.set_same_match([(x.path, badge_text(x)) for x in same], c.path)

    def _info_html(self, c):
        info = []
        if c.won is not None:
            info.append('<span style="color:%s;font-weight:bold">%s</span>' %
                        ('#4cc38a' if c.won else '#f27d8a', '胜利' if c.won else '失败'))
        for b in (c.score, ('KDA ' + c.kda) if c.kda else '', c.mode, c.date_str,
                  data.fmt_dur(c.duration_s), c.resolution, data.fmt_size(c.size)):
            if b:
                info.append(b)
        return '&nbsp;&nbsp;·&nbsp;&nbsp;'.join(info)

    def _real_size(self, path, w, h):
        """记录里的分辨率不一定准：以解码出来的真实画面大小为准。"""
        real = '%dx%d' % (w, h)
        for c in self.clips:
            if c.path == path:
                if c.resolution.replace('×', 'x') != real:
                    applog.log.info('分辨率以文件为准：%s 记录 %s，实际 %s', os.path.basename(path), c.resolution, real)
                    c.resolution = real
                    if self._current is not None and self._current.path == path:
                        self.player.info.setText(self._info_html(c))
                break

    COMPACT_W = 1240   # 内容区（不含左栏）比这个窄就用「单独播放页」

    def _sel_fired(self):
        if self._compact and self.root_stack.currentWidget() is not self.player_page:
            return
        self._open_current()

    def _clicked(self, ix):
        if not self._compact:
            return
        c = self.view.current_clip()
        if c is None:
            return
        self._sel_timer.stop()
        self.root_stack.setCurrentWidget(self.player_page)
        if self._current is not None and self._current.path == c.path:
            self.player.play()
        else:
            self._open(c, True)
        self.player.setFocus()

    def _close_player_page(self):
        if self.root_stack.currentWidget() is self.player_page:
            self.player.pause()
            self.root_stack.setCurrentWidget(self.split)
            self.view.setFocus()

    def _apply_layout_mode(self):
        if self._fs_host is not None or not hasattr(self, 'root_stack'):
            return
        compact = self.root_stack.width() < self.COMPACT_W
        if compact == self._compact:
            return
        self._compact = compact
        applog.log.info('布局：%s（内容区宽 %d）', '窄窗口·单独播放页' if compact else '宽窗口·右侧播放器',
                        self.root_stack.width())
        if compact:
            self._wide_sizes = self.split.sizes()
            idx = self.split.indexOf(self.player)
            self.split.replaceWidget(idx, self._pholder)
            self._pholder.hide()
            self.page_lay.addWidget(self.player, 1)
            self.player.show()
        else:
            on_page = self.root_stack.currentWidget() is self.player_page
            self.page_lay.removeWidget(self.player)
            idx = self.split.indexOf(self._pholder)
            self.split.replaceWidget(idx, self.player)
            self.player.show()
            if getattr(self, '_wide_sizes', None) and self._wide_sizes[1] > 0:
                self.split.setSizes(self._wide_sizes)
            if on_page:
                self.root_stack.setCurrentWidget(self.split)

    def resizeEvent(self, e):
        super().resizeEvent(e)
        QTimer.singleShot(0, self._apply_layout_mode)

    def _pick(self, path):
        for c in self.clips:
            if c.path == path:
                if not self.view.select_path(path):
                    self._open(c)
                return

    def _move(self, d):
        if not self.visible:
            return
        r = self.view.model_.row_of(self._current.path) if self._current else -1
        r = (r + d) % len(self.visible) if r >= 0 else 0
        self.view.setCurrentIndex(self.view.model_.index(r))
        self.view.scrollTo(self.view.model_.index(r))
        self._sel_timer.stop()
        self._open_current()

    def _thumb_ready(self, src):
        if self._current is not None and self._current.poster == src:
            self.player.set_poster(self.thumbs.get(src))

    def _vol_changed(self, v):
        self.cfg['volume'] = v
        if not hasattr(self, '_vol_save'):
            self._vol_save = QTimer(self, singleShot=True, interval=800)
            self._vol_save.timeout.connect(lambda: save_cfg(self.cfg))
        self._vol_save.start()

    # ------------------------------------------------------------ 右键菜单
    def clip_menu(self, pos):
        ix = self.view.indexAt(pos)
        if not ix.isValid():
            return
        c = self.view.model_.clip(ix.row())
        m = QMenu(self)
        m.addAction('播放', lambda: (self.view.setCurrentIndex(ix), self._open(c, True)))
        m.addAction('取消收藏' if c.path in self.favs else '收藏', lambda: self.toggle_fav(c))
        if c.match_id:
            m.addAction('只看这一场的视频', lambda: self._only_match(c.match_id))
        m.addSeparator()
        sub = m.addMenu('发到手机')
        sub.addAction('原视频', lambda: self.send_to_phone(c, 'orig'))
        a = sub.addAction('拉伸版（16:9，和游戏里一样）', lambda: self.send_to_phone(c, 'stretch'))
        a.setEnabled(bool(remote_ffmpeg()))
        m.addSeparator()
        m.addAction('在文件夹中显示', lambda: reveal(c.path))
        m.addAction('复制到…（文件名带几杀）', lambda: self.copy_clip(c))
        m.addAction('复制文件路径', lambda: QApplication.clipboard().setText(c.path))
        sub = m.addMenu('手动标记几杀')
        for k in (5, 4, 3, 0):
            sub.addAction(data.KILL_LABELS.get(k, '不是多杀'), lambda k=k: self.mark(c, k))
        sub.addSeparator()
        sub.addAction('恢复自动识别', lambda: self.mark(c, None))
        m.addSeparator()
        m.addAction('删除到回收站…', lambda: self.trash(c))
        m.exec(self.view.viewport().mapToGlobal(pos))

    def save(self):
        save_cfg(self.cfg)

    def apply_setting(self, k, v):
        """维护助手改了设置后，同步到界面。"""
        if k == 'autoplay':
            self.settings.cb_autoplay.setChecked(bool(v))
        elif k == 'auto_next':
            self.settings.cb_autonext.setChecked(bool(v))
            self.player.btn_auto.setChecked(bool(v))
        elif k == 'stretch':
            self.player.set_stretch(bool(v))
        elif k == 'stretch_mode':
            self.transfer.hub.stretcher.mode = v
            cb = self.transfer_page.cb_stretch
            cb.setCurrentIndex(max(0, cb.findData(v)))
        elif k == 'close_to_tray':
            self.transfer_page.cb_tray.setChecked(bool(v))
        elif k == 'remote_recv_dir':
            self.transfer.hub.recv_dir = v
            self.transfer_page.recv.setText(v)
        elif k == 'volume':
            self.player.vol.setValue(int(v))
        elif k == 'agent_fab':
            self.settings.cb_agent.setChecked(bool(v))

    # ------------------------------------------------------------ 手机互传
    def send_to_phone(self, c, variant):
        if not self.transfer.on:
            if QMessageBox.question(self, '手机互传没开', '要先开启手机互传并配对手机。现在去设置？') == QMessageBox.Yes:
                self.nav.setCurrentItem(self._nav_items['transfer'])
            return
        x = self.transfer.enqueue(c, variant)
        if x is None:
            self.status.showMessage('拉伸版需要 ffmpeg，安装包里没找到', 8000)
            return
        self.transfer_page._queue_row(x)
        self.status.showMessage('已加入「发到手机」：手机打开 App 时会自动下载%s' %
                                ('（拉伸版正在电脑上转码）' if variant == 'stretch' else ''), 8000)

    def _transfer_event(self, kind, d):
        if kind == 'received':
            self.status.showMessage('收到手机传来的文件：%s' % d['path'], 10000)
            if self.tray is not None and not self.isVisible():
                self.tray.showMessage('收到手机文件', os.path.basename(d['path']))

    def set_transfer_badge(self, state):
        if self.tray is not None:
            self.tray.setToolTip('精彩瞬间管理器 · 手机互传：%s' %
                                 {'connected': '外网已连通', 'starting': '连接中', 'error': '出错'}.get(state, '局域网'))

    def update_tray(self):
        from PySide6.QtWidgets import QSystemTrayIcon
        want = self.transfer.on and QSystemTrayIcon.isSystemTrayAvailable()
        if want and self.tray is None:
            self.tray = QSystemTrayIcon(self.windowIcon(), self)
            menu = QMenu()
            menu.addAction('打开精彩瞬间管理器', self.show_from_tray)
            menu.addSeparator()
            menu.addAction('退出', self.quit_app)
            self.tray.setContextMenu(menu)
            self._tray_menu = menu
            self.tray.activated.connect(lambda r: r in (QSystemTrayIcon.Trigger, QSystemTrayIcon.DoubleClick)
                                        and self.show_from_tray())
            self.tray.setToolTip('精彩瞬间管理器 · 手机互传')
            self.tray.show()
        elif not want and self.tray is not None:
            self.tray.hide()
            self.tray.deleteLater()
            self.tray = None

    def show_from_tray(self):
        self.show()
        if self.isMinimized():
            self.showNormal()
        self.raise_()
        self.activateWindow()

    def quit_app(self):
        self._quitting = True
        self.close()
        QApplication.instance().quit()

    def toggle_fav(self, c):
        if c.path in self.favs:
            self.favs.discard(c.path)
        else:
            self.favs.add(c.path)
        self.cfg['favs'] = sorted(self.favs)
        save_cfg(self.cfg)
        if self._current is not None and self._current.path == c.path:
            self.player.set_fav(c.path in self.favs)
        if self.category == 'fav':
            self.apply_filters()
        else:
            self.view.model_.refresh_row(c.path)
            n = sum(1 for x in self.clips if x.path in self.favs)
            self._nav_items['fav'].setData(Qt.UserRole + 2, n)

    def mark(self, c, k):
        key = os.path.normcase(c.path)
        if k is None:
            self.cfg['overrides'].pop(key, None)
            save_cfg(self.cfg)
            self.rescan()
            return
        self.cfg['overrides'][key] = k
        save_cfg(self.cfg)
        c.kills, c.source = k, 'manual'
        self.apply_filters()

    def copy_clip(self, c):
        d = QFileDialog.getExistingDirectory(self, '复制到哪个文件夹')
        if not d:
            return
        label = data.KILL_LABELS.get(c.kills, '')
        name = os.path.basename(c.path)
        prefix = '_'.join(b for b in (label, c.agent, c.map) if b)
        if prefix:
            name = '%s_%s' % (prefix, name)
        try:
            shutil.copy2(c.path, os.path.join(d, name))
            self.status.showMessage('已复制到 ' + d, 6000)
        except Exception as e:
            QMessageBox.warning(self, '复制失败', str(e))

    def trash(self, c):
        if QMessageBox.question(self, '删除视频', '把这个视频移到回收站？\n\n%s' % c.path) != QMessageBox.Yes:
            return
        if self._current is not None and self._current.path == c.path:
            self.player.stop()
            self._current = None
        ok = QFile.moveToTrash(c.path)
        if isinstance(ok, tuple):
            ok = ok[0]
        if not ok:
            QMessageBox.warning(self, '删除失败', '没能移到回收站，文件可能正在被占用。')
            return
        self.clips = [x for x in self.clips if x.path != c.path]
        self.transfer.set_clips(self.clips)
        self.apply_filters()
        self.status.showMessage('已移到回收站', 5000)

    # ------------------------------------------------------------ 对局回放
    def render_replays(self):
        t = self.rtable
        t.setSortingEnabled(False)
        t.clearSelection()
        t.setRowCount(len(self.replays))
        for i, r in enumerate(self.replays):
            mk = '、'.join(r.multikills) if r.multikills else ''
            cells = [SortItem(r.date_str, r.time_ms), QTableWidgetItem(r.agent), QTableWidgetItem(r.map),
                     QTableWidgetItem(mk), SortItem(data.fmt_size(r.size), r.size), QTableWidgetItem(r.match_id)]
            cells[0].setData(Qt.UserRole, r)
            if mk:
                cells[3].setForeground(QColor('#ff4655'))
                f = cells[3].font()
                f.setBold(True)
                cells[3].setFont(f)
            cells[5].setForeground(QColor('#9a9a9a'))
            for j, cell in enumerate(cells):
                t.setItem(i, j, cell)
        t.setSortingEnabled(True)
        t.sortItems(0, Qt.DescendingOrder)

    def _current_replay(self):
        rows = self.rtable.selectionModel().selectedRows()
        return self.rtable.item(rows[0].row(), 0).data(Qt.UserRole) if rows else None

    def _replay_clips(self):
        r = self._current_replay()
        if r is None:
            return
        if not any(c.match_id.lower() == r.match_id.lower() for c in self.clips):
            self.status.showMessage('这场没有对应的精彩瞬间视频', 5000)
            return
        mid = next(c.match_id for c in self.clips if c.match_id.lower() == r.match_id.lower())
        self.nav.setCurrentItem(self._nav_items['all'])
        self._only_match(mid)

    def replay_menu(self, pos):
        r = self._current_replay()
        if not r:
            return
        m = QMenu(self)
        m.addAction('查看这场的精彩瞬间', self._replay_clips)
        m.addAction('在文件夹中显示', lambda: reveal(r.path))
        m.addAction('复制对局 ID', lambda: QApplication.clipboard().setText(r.match_id))
        m.addAction('备份到…', lambda: self._backup(r))
        m.exec(self.rtable.viewport().mapToGlobal(pos))

    def _backup(self, r):
        d = QFileDialog.getExistingDirectory(self, '备份到哪个文件夹')
        if d:
            try:
                shutil.copy2(r.path, d)
                self.status.showMessage('已备份到 ' + d, 6000)
            except Exception as e:
                QMessageBox.warning(self, '备份失败', str(e))

    # ------------------------------------------------------------ 其他
    def _fullscreen(self, on):
        """全屏：把播放器移到一个铺满屏幕的无边框窗口里，主窗口本身不动。
        （v0.4/v0.5 让主窗口自己全屏，Windows 上会出现底部黑边、任务栏盖不住、退出后窗口框错位。）"""
        if hasattr(self, 'agent'):
            self.agent.suppress(bool(on))
        if on:
            if self._fs_host is not None:
                return
            self._fs_state = self.split.sizes()
            idx = self.split.indexOf(self.player)
            holder = QWidget()
            if idx >= 0:
                self.split.replaceWidget(idx, holder)
            else:
                self.page_lay.replaceWidget(self.player, holder)
            host = _FullscreenHost(self)
            host.layout().addWidget(self.player)
            scr = self.screen() or QApplication.primaryScreen()
            host.setGeometry(scr.geometry())
            self._fs_host = (host, holder, idx)
            host.showFullScreen()
            host.raise_()
            host.activateWindow()
            self.player.setFocus()
        else:
            if self._fs_host is None:
                return
            host, holder, idx = self._fs_host
            self._fs_host = None
            host.hide()
            if idx >= 0:
                self.split.replaceWidget(idx, self.player)
            else:
                self.page_lay.replaceWidget(holder, self.player)
            holder.deleteLater()
            self.player.show()
            if self._fs_state and idx >= 0:
                self.split.setSizes(self._fs_state)
            self._fs_state = None
            host.deleteLater()
            self.raise_()
            self.activateWindow()
            self.player.setFocus()

    def _sync_frame(self):
        if not self.custom_title:
            return
        m = 0 if (self.isMaximized() or self.isFullScreen() or getattr(self, '_native_frame', False)) else 1
        # 普通无边框窗口自己留 1px 细边；Windows 原生边框模式由 DWM 画圆角细边和阴影
        self.setContentsMargins(m, m, m, m)
        if self.title_bar is not None:
            self.title_bar.sync_state()

    def changeEvent(self, e):
        super().changeEvent(e)
        from PySide6.QtCore import QEvent
        if e.type() == QEvent.WindowStateChange:
            self._sync_frame()

    def showEvent(self, e):
        super().showEvent(e)
        if not getattr(self, '_win_fixed', False):
            self._win_fixed = True
            if self.custom_title:
                self._native_frame = titlebar.win_native_frame(self)
                if self._native_frame:
                    self._edge.reset()
                    QApplication.instance().removeEventFilter(self._edge)   # 边缘拉伸交给系统
                    self._sync_frame()
                else:
                    titlebar.win_fix_styles(self)
            else:
                titlebar.win_dark_caption(self)

    def nativeEvent(self, event_type, message):
        if getattr(self, '_native_frame', False):
            try:
                return titlebar.win_native_event(self, message)
            except Exception:
                pass
        return super().nativeEvent(event_type, message)

    def _restore_geometry(self):
        g = self.cfg.get('geometry')
        if g:
            try:
                self.restoreGeometry(QByteArray.fromHex(g.encode()))
            except Exception:
                pass
        s = self.cfg.get('split')
        if s:
            self.split.setSizes(s)

    def closeEvent(self, e):
        if (not self._quitting and self.transfer.on and self.cfg.get('close_to_tray', True)
                and self.tray is not None):
            self.player.pause()
            self.cfg['geometry'] = bytes(self.saveGeometry().toHex()).decode()
            save_cfg(self.cfg)
            e.ignore()
            self.hide()
            if not self.cfg.get('tray_tip_shown'):
                self.cfg['tray_tip_shown'] = True
                self.tray.showMessage('还在后台运行', '手机互传保持开着。要彻底退出，右键托盘图标选「退出」。')
            return
        self.transfer.stop()
        if hasattr(self, 'agent'):
            self.agent.shutdown()
        if self.player.is_fullscreen():
            self.player.set_fullscreen(False)
        self.cfg['geometry'] = bytes(self.saveGeometry().toHex()).decode()
        if not self._compact:
            self.cfg['split'] = self.split.sizes()
        save_cfg(self.cfg)
        self.player.stop()
        if self._thread is not None and self._thread.isRunning():
            self._thread.quit()
            self._thread.wait(1500)
        super().closeEvent(e)


STYLE = """
* { font-family:'Segoe UI Variable Text','Microsoft YaHei UI','Microsoft YaHei','Segoe UI'; font-size:13px; }
QMainWindow, QWidget { background:#272727; color:#f2f2f2; }
QMainWindow#mainWin { background:#383838; }
QLabel#appName { font-size:15px; font-weight:bold; color:#f2f2f2; background:transparent; }
QFrame#side { background:#202020; border-right:1px solid #333333; }
QFrame#side QWidget { background:transparent; }
QFrame#sep { background:#333333; border:none; }
QFrame#side QLabel#logoMark { background:#c42b3c; color:#ffffff; border-radius:6px; font-size:15px; font-weight:bold; }
QLabel#logo { font-size:14px; font-weight:600; color:#f2f2f2; }
QLabel#sideInfo { color:#9a9a9a; font-size:11px; }
QLabel#pageTitle { font-size:20px; font-weight:600; color:#f2f2f2; }
QListWidget#nav { background:transparent; border:none; outline:none; }
QListWidget#nav::item { background:transparent; }
QLabel#sub { color:#a8a8a8; }
QLabel#note { color:#a8a8a8; padding:6px 2px 8px 2px; }
QLabel#empty { color:#9a9a9a; font-size:15px; }
QLineEdit, QComboBox { background:#2d2d2d; color:#e8e8e8; border:1px solid #3d3d3d; border-radius:4px; padding:5px 8px; min-height:18px; }
QLineEdit:focus { border-bottom:1px solid #ff4655; }
QComboBox:hover { background:#333333; }
QComboBox:focus { border-color:#5a5a5a; }
QLineEdit#search { background:#1f1f1f; border:1px solid #3d3d3d; border-bottom:1px solid #8a8a8a; padding:6px 8px; }
QLineEdit#search:focus { border-bottom:1px solid #ff4655; }
QComboBox { padding-right:26px; }
QComboBox::drop-down { border:none; width:24px; subcontrol-origin:padding; subcontrol-position:center right; }
QComboBox::down-arrow { image:url(@ARROW@); width:10px; height:10px; }
QComboBox::down-arrow:on { image:url(@ARROW_UP@); }
QComboBox QAbstractItemView { background:#2b2b2b; color:#e8e8e8; border:1px solid #3d3d3d; selection-background-color:#3d3d3d; outline:none; }
QComboBox:disabled, QPushButton:disabled, QLineEdit:disabled { color:#6a6a6a; }
QPushButton { background:#2d2d2d; border:1px solid #3d3d3d; border-radius:5px; padding:6px 12px; color:#f2f2f2; }
QPushButton:hover { background:#363636; }
QPushButton:pressed { background:#2a2a2a; }
QPushButton#scan { font-size:13px; }
QWidget#segBox { background:#2d2d2d; border:1px solid #383838; border-radius:5px; }
QPushButton#seg { background:transparent; border:none; color:#cfcfcf; padding:4px 16px; border-radius:4px; }
QPushButton#seg:hover { background:#363636; }
QPushButton#seg:checked { background:#454545; color:#ffffff; font-weight:600; }
QPushButton#chip { padding:3px 10px; border-radius:11px; background:#2d2d2d; }
QPushButton#chip:hover { background:#363636; }
QPushButton#chip:checked { background:#33272a; border-color:#ff4655; color:#fff; }
QPushButton#ghost { border:none; background:transparent; color:#f5c451; }
QPushButton#ghost:hover { color:#ffd970; background:transparent; }
QListView { background:#272727; border:none; outline:none; }
QTableWidget { background:#272727; alternate-background-color:#2b2b2b; border:none; border-radius:8px; outline:none; }
QTableWidget::item { padding:0 10px; }
QTableWidget::item:selected { background:#333333; color:#fff; }
QHeaderView::section { background:#272727; color:#9a9a9a; border:none; border-bottom:1px solid #333333; padding:8px 10px; }
QWidget#playerPanel { background:#232323; }
QLabel#playerTitle { font-size:15px; font-weight:600; background:transparent; }
QLabel#playerInfo { color:#a8a8a8; background:transparent; font-size:12px; }
QLabel#time { color:#d0d0d0; padding-left:6px; background:transparent; }
QCheckBox { spacing:6px; color:#e8e8e8; background:transparent; }
QCheckBox::indicator { width:14px; height:14px; border:1px solid #5a5a5a; border-radius:3px; background:#2d2d2d; }
QCheckBox::indicator:checked { background:#c42b3c; border-color:#c42b3c; }
QPushButton#playBtn { background:#c42b3c; border:1px solid #c42b3c; border-radius:8px; min-width:40px; padding:4px 10px; }
QPushButton#playBtn:hover { background:#d63648; border-color:#d63648; }
QSlider::groove:horizontal { height:4px; background:rgba(255,255,255,0.22); border-radius:2px; }
QSlider::sub-page:horizontal { background:#ff4655; border-radius:2px; }
QSlider::handle:horizontal { background:#ece8e1; width:12px; margin:-4px 0; border-radius:6px; }
QSlider::handle:horizontal:hover { background:#ffffff; }
QScrollBar:vertical { background:transparent; width:10px; margin:2px; }
QScrollBar::handle:vertical { background:#454545; border-radius:4px; min-height:40px; }
QScrollBar::handle:vertical:hover { background:#555555; }
QScrollBar::add-line, QScrollBar::sub-line { height:0; width:0; }
QScrollBar::add-page, QScrollBar::sub-page { background:transparent; }
QScrollBar:horizontal { background:transparent; height:10px; margin:2px; }
QScrollBar::handle:horizontal { background:#454545; border-radius:4px; min-width:40px; }
QSplitter::handle { background:#272727; border-left:1px solid #333333; }
QSplitter::handle:hover { background:#ff4655; border:none; }
QStatusBar { background:#1c1c1c; color:#9a9a9a; border-top:1px solid #333333; font-size:12px; }
QStatusBar QLabel { background:transparent; color:#9a9a9a; }
QMenu { background:#2b2b2b; border:1px solid #3d3d3d; padding:4px; border-radius:6px; }
QMenu::item { padding:6px 22px; border-radius:4px; background:transparent; }
QMenu::item:selected { background:#3d3d3d; }
QMenu::separator { height:1px; background:#3d3d3d; margin:4px 6px; }
QToolTip { background:#2b2b2b; color:#f2f2f2; border:1px solid #3d3d3d; }
QDialog { background:#272727; }
QWidget#settings { background:#272727; }
QLabel#h1 { font-size:20px; font-weight:600; }
QLabel#h2 { font-size:15px; font-weight:600; color:#f2f2f2; background:transparent; }
QFrame#card { background:#2b2b2b; border:1px solid #383838; border-radius:8px; }
QFrame#card QLabel, QFrame#card QCheckBox { background:transparent; }
QLabel#kbd { background:#2d2d2d; border:1px solid #3d3d3d; border-bottom:2px solid #262626; border-radius:5px;
  padding:2px 8px; color:#f2f2f2; font-family:'Consolas','Microsoft YaHei UI'; font-size:12px; }
QComboBox[active="true"] { border-color:#7a3a41; background:#33272a; color:#ffffff; }
QPushButton#link { background:transparent; border:none; color:#ff6b78; padding:6px 4px; }
QPushButton#link:hover { color:#ff97a0; text-decoration:underline; background:transparent; }
QLabel#h3 { color:#d0d0d0; padding-top:4px; }
QListWidget#dirs { background:#232323; border:1px solid #383838; border-radius:6px; padding:4px; }
QListWidget#dirs::item:selected { background:#3d3d3d; color:#ffffff; }
QLabel#mono { color:#d0d0d0; background:#232323; border:1px solid #383838; border-radius:6px; padding:6px 10px;
  font-family:'Consolas','Microsoft YaHei UI'; font-size:12px; }
QPushButton#primary { background:#c42b3c; border-color:#c42b3c; color:#fff; font-weight:600; padding:7px 18px; }
QPushButton#primary:hover { background:#d63648; border-color:#d63648; }
QPushButton#primary:disabled { background:#4a2a2e; border-color:#4a2a2e; color:#b09a9c; }
QLabel[warn="true"] { color:#f5c451; }
QProgressBar { background:#3a3a3a; border:none; border-radius:2px; }
QProgressBar::chunk { background:#ff4655; border-radius:2px; }
QProgressBar[phase="up"]::chunk { background:#4cc38a; }
QWidget#playerBar { background:#232323; }
QPushButton#tool { background:transparent; border:1px solid transparent; border-radius:7px; padding:4px 6px; color:#e8e8e8; }
QPushButton#tool:hover { background:rgba(255,255,255,0.10); }
QPushButton#tool:checked { background:#33272a; border-color:#7a3a41; color:#fff; }
QPushButton#tool::menu-indicator { width:0; image:none; }
QLabel#osd { color:#f5c451; font-weight:bold; padding-left:6px; background:transparent; }
"""


_ICONS = {
    'arrow.svg': '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><path d="M1.5 3.5 5 7 8.5 3.5" '
                 'fill="none" stroke="#bdbdbd" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/></svg>',
    'arrow_up.svg': '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><path d="M1.5 6.5 5 3 8.5 6.5" '
                    'fill="none" stroke="#ff4655" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/></svg>',
    'search.svg': '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><circle cx="7" cy="7" r="4.6" fill="none" '
                  'stroke="#bdbdbd" stroke-width="1.6"/><path d="M10.4 10.4 14 14" stroke="#bdbdbd" stroke-width="1.6" '
                  'stroke-linecap="round"/></svg>',
}


def ui_icon(name):
    d = os.path.join(CFG_DIR, 'ui')
    p = os.path.join(d, name)
    try:
        os.makedirs(d, exist_ok=True)
        if not os.path.exists(p) or open(p, encoding='utf-8').read() != _ICONS[name]:
            with open(p, 'w', encoding='utf-8') as f:
                f.write(_ICONS[name])
    except Exception:
        pass
    return p.replace('\\', '/')


def app_style():
    return STYLE.replace('@ARROW@', ui_icon('arrow.svg')).replace('@ARROW_UP@', ui_icon('arrow_up.svg'))


def main():
    if hasattr(Qt, 'HighDpiScaleFactorRoundingPolicy'):
        from PySide6.QtGui import QGuiApplication
        QGuiApplication.setHighDpiScaleFactorRoundingPolicy(Qt.HighDpiScaleFactorRoundingPolicy.PassThrough)
    app = QApplication(sys.argv)
    app.setApplicationName(APP_NAME)
    app.setStyleSheet(app_style())
    applog.setup(VERSION)
    w = Main()
    if '--tray' in sys.argv and w.transfer.on:
        w.update_tray()          # 开机自启：只在托盘里跑
    else:
        w.show()
    if '--selftest' in sys.argv:
        # 打包后自检：窗口能起来、多媒体插件能加载，4 秒后自动退出
        from PySide6.QtCore import QTimer
        from PySide6.QtMultimedia import QMediaPlayer, QAudioOutput
        _p = QMediaPlayer(); _a = QAudioOutput(); _p.setAudioOutput(_a)
        w.showMaximized()
        log = []
        res = {'ok': True}

        def chk(tag, cond):
            log.append('%s %s' % ('OK  ' if cond else 'FAIL', tag))
            if not cond:
                res['ok'] = False

        def step1():
            from PySide6.QtMultimedia import QMediaFormat
            fmts = QMediaFormat().supportedFileFormats(QMediaFormat.Decode)
            chk('视频解码后端（%d 种格式）' % len(fmts), QMediaFormat.MPEG4 in fmts)
            pm = svg_pixmap('settings', '#ffffff', 16)
            chk('SVG 图标', not pm.isNull())
            chk('播放器错误 %s' % _p.errorString(), _p.error() == QMediaPlayer.NoError)
            w.player.set_stretch(True)
            vb = w.player.vbox
            vb.resize(800, 600)
            vb._place()
            g = vb.view.geometry()
            chk('拉伸画面比例 %s 目标 %.3f' % (g, vb.target_aspect()),
                g.height() > 0 and abs(g.width() / g.height() - vb.target_aspect()) < 0.02)
            w.player.set_stretch(False)
            from valmoments import remote as _rm
            ff = _rm.ffmpeg_path()
            chk('ffmpeg %s' % ff, bool(ff))
            if ff:
                encs = _rm.Stretcher()._encoders(ff)
                chk('拉伸编码器 %s' % encs, 'h264_mf' in encs)
                chk('快速拉伸（h264_metadata）', _rm.Stretcher()._has_bsf(ff, 'h264_metadata'))
            try:
                from valmoments.transfer_ui import qr_pixmap
                chk('二维码', qr_pixmap('{"t":"x"}') is not None)
            except Exception as ex:
                chk('二维码 %s' % ex, False)
            chk('手机 App 安装包 %s' % _rm.apk_path(), bool(_rm.apk_path()))
            try:
                from valmoments import agent as _ag
                enc = _ag.protect('sk-selftest')
                chk('助手密钥加密 %s' % enc[:6], enc.startswith('dpapi:' if sys.platform.startswith('win') else 'b64:')
                    and _ag.unprotect(enc) == 'sk-selftest')
                chk('助手悬浮按钮', w.agent.fab.isVisible())
                w.agent.open()
                chk('助手面板打开', w.agent.panel.isVisible())
                w.agent.panel.hide()
                chk('互传 IPv6 地址探测 %s' % _rm.ipv6_addrs(), isinstance(_rm.ipv6_addrs(), list))
            except Exception as ex:
                chk('维护助手 %s' % ex, False)
            hub = _rm.Hub()
            hub.token = 'selftest'
            srv = _rm.Server(hub, 53499)
            chk('互传服务启动', srv.start())
            try:
                import urllib.request as _ur
                op = _ur.build_opener(_ur.ProxyHandler({}))
                body = op.open('http://127.0.0.1:%d/api/ping' % srv.port, timeout=5).read()
                chk('互传服务 ping %s' % body[:40], b'ValMoments' in body)
            except Exception as ex:
                chk('互传服务 ping %s' % ex, False)
            srv.stop()
            scr = w.screen() or QApplication.primaryScreen()
            chk('最大化不盖任务栏 %s in %s' % (w.geometry(), scr.availableGeometry()),
                scr.availableGeometry().adjusted(-2, -2, 2, 2).contains(w.geometry()) or not w.custom_title)
            chk('原生边框（圆角/阴影）%s' % getattr(w, '_native_frame', None),
                getattr(w, '_native_frame', False) or not sys.platform.startswith('win') or not w.custom_title)
            res['state'] = w.windowState()
            res['geo'] = w.geometry()
            w.player._fs = True
            w._fullscreen(True)

        def step2():
            h = w._fs_host[0] if w._fs_host else None
            chk('全屏窗口出现', h is not None and h.isVisible())
            if h is not None:
                chk('全屏铺满屏幕 %s vs %s' % (h.geometry(), h.screen().geometry()),
                    h.geometry() == h.screen().geometry())
                chk('播放器在全屏窗口里', w.player.window() is h)
            chk('主窗口状态没变', w.windowState() == res['state'])
            w.player._fs = False
            w._fullscreen(False)

        def step3():
            chk('播放器回到主窗口', w.player.window() is w and (w.split.indexOf(w.player) == 1 or w.page_lay.indexOf(w.player) >= 0))
            chk('主窗口状态没变', w.windowState() == res['state'])
            chk('主窗口大小没变 %s vs %s' % (w.geometry(), res['geo']), w.geometry() == res['geo'])
            w.showNormal()
            w.resize(900, 640)   # CI 屏幕只有 1024x768
            res['pos'] = w.pos()

        def step4():
            chk('还原后大小正确 %s' % w.size(), abs(w.width() - 900) <= 2 and abs(w.height() - 640) <= 2)
            w._apply_layout_mode()
            chk('窄窗口用单独播放页 %d' % w.root_stack.width(), w._compact and w.page_lay.indexOf(w.player) >= 0)
            w.COMPACT_W = 300     # CI 屏幕小，用改阈值的方式模拟宽窗口
            w._apply_layout_mode()
            chk('宽窗口播放器回右侧 %d' % w.root_stack.width(), (not w._compact) and w.split.indexOf(w.player) == 1)
            try:
                with open(os.path.join(os.path.dirname(sys.executable), 'selftest.log'), 'w', encoding='utf-8') as f:
                    f.write('\n'.join(log))
            except Exception:
                pass
            app.exit(0 if res['ok'] else 3)

        QTimer.singleShot(1500, step1)
        QTimer.singleShot(2500, step2)
        QTimer.singleShot(3500, step3)
        QTimer.singleShot(4500, step4)
        QTimer.singleShot(9000, lambda: app.exit(4))
    sys.exit(app.exec())


if __name__ == '__main__':
    main()
