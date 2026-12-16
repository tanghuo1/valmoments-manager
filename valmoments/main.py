# -*- coding: utf-8 -*-
"""无畏契约精彩瞬间管理器 —— 主窗口。"""
import json
import os
import shutil
import subprocess
import sys

from PySide6.QtCore import QByteArray, QFile, QObject, QSize, Qt, QThread, QTimer, Signal
from PySide6.QtGui import QAction, QColor, QFont, QKeySequence, QPainter, QShortcut
from PySide6.QtWidgets import (QAbstractItemView, QApplication, QButtonGroup, QComboBox, QDialog,
                               QDialogButtonBox, QFileDialog, QFrame, QHBoxLayout, QHeaderView,
                               QLabel, QLineEdit, QListWidget, QListWidgetItem, QMainWindow, QMenu,
                               QMessageBox, QPushButton, QSplitter, QStackedWidget, QTableWidget,
                               QTableWidgetItem, QVBoxLayout, QWidget, QStyle, QStyledItemDelegate)

if __package__ in (None, ''):
    sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
    from valmoments import data
    from valmoments.player import Player
    from valmoments.thumbs import ThumbCache
    from valmoments.views import ClipView, badge_text
else:
    from . import data
    from .player import Player
    from .thumbs import ThumbCache
    from .views import ClipView, badge_text

APP_NAME = '无畏契约精彩瞬间管理器'
VERSION = '0.3'
CFG_DIR = os.path.join(os.environ.get('APPDATA') or os.path.expanduser('~'), 'ValMomentsManager')
CFG_PATH = os.path.join(CFG_DIR, 'config.json')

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


class NavDelegate(QStyledItemDelegate):
    """左侧导航：名称靠左、数量靠右。"""
    def paint(self, p, opt, ix):
        key = ix.data(Qt.UserRole)
        if key is None:   # 分组标题
            p.save()
            p.setPen(QColor('#5d6b78'))
            p.drawText(opt.rect.adjusted(10, 6, 0, 0), Qt.AlignLeft | Qt.AlignVCenter, ix.data(Qt.DisplayRole))
            p.restore()
            return
        p.save()
        p.setRenderHint(QPainter.Antialiasing)
        r = opt.rect.adjusted(0, 2, 0, -2)
        sel = bool(opt.state & QStyle.State_Selected)
        hov = bool(opt.state & QStyle.State_MouseOver)
        if sel or hov:
            p.setPen(Qt.NoPen)
            p.setBrush(QColor('#ff4655') if sel else QColor('#16222e'))
            p.drawRoundedRect(r, 6, 6)
        f = QFont(opt.font)
        f.setBold(sel)
        p.setFont(f)
        p.setPen(QColor('#ffffff') if sel else QColor('#c8ccd0'))
        p.drawText(r.adjusted(12, 0, -10, 0), Qt.AlignLeft | Qt.AlignVCenter, ix.data(Qt.UserRole + 1))
        n = ix.data(Qt.UserRole + 2)
        if n is not None:
            p.setPen(QColor('#ffffff') if sel else QColor('#6f7c88'))
            p.drawText(r.adjusted(12, 0, -10, 0), Qt.AlignRight | Qt.AlignVCenter, str(n))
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


# ------------------------------------------------------------------ 目录设置
class DirDialog(QDialog):
    def __init__(self, cfg, auto_clip, auto_replay, parent=None):
        super().__init__(parent)
        self.setWindowTitle('目录设置')
        self.resize(680, 460)
        lay = QVBoxLayout(self)
        lay.addWidget(QLabel('自动找到的目录（不用设置）：'))
        auto = QListWidget()
        for d in auto_clip:
            auto.addItem('精彩瞬间    ' + d)
        for d in auto_replay:
            auto.addItem('对局回放    ' + d)
        if not auto_clip and not auto_replay:
            auto.addItem('（没有自动找到，请在下面手动添加）')
        auto.setMaximumHeight(120)
        lay.addWidget(auto)
        self.clip_list = self._section(lay, '手动添加的精彩瞬间目录：', cfg['clip_dirs'])
        self.rep_list = self._section(lay, '手动添加的对局回放目录：', cfg['replay_dirs'])
        errs = data.db_errors()
        if errs:
            e = QLabel('无畏时刻记录读取提示：\n' + '\n'.join(errs[:4]))
            e.setObjectName('sub')
            e.setWordWrap(True)
            lay.addWidget(e)
        bb = QDialogButtonBox(QDialogButtonBox.Ok | QDialogButtonBox.Cancel)
        bb.button(QDialogButtonBox.Ok).setText('保存并重新扫描')
        bb.button(QDialogButtonBox.Cancel).setText('取消')
        bb.accepted.connect(self.accept)
        bb.rejected.connect(self.reject)
        lay.addWidget(bb)

    def _section(self, lay, label, items):
        lay.addWidget(QLabel(label))
        row = QHBoxLayout()
        lst = QListWidget()
        lst.addItems(items)
        lst.setMaximumHeight(90)
        row.addWidget(lst, 1)
        col = QVBoxLayout()
        add, rm = QPushButton('添加…'), QPushButton('移除')
        add.clicked.connect(lambda: self._add(lst))
        rm.clicked.connect(lambda: [lst.takeItem(lst.row(i)) for i in lst.selectedItems()])
        col.addWidget(add)
        col.addWidget(rm)
        col.addStretch()
        row.addLayout(col)
        lay.addLayout(row)
        return lst

    def _add(self, lst):
        d = QFileDialog.getExistingDirectory(self, '选择文件夹')
        if d:
            lst.addItem(os.path.normpath(d))

    def result_dirs(self):
        get = lambda l: [l.item(i).text() for i in range(l.count())]
        return get(self.clip_list), get(self.rep_list)


# ------------------------------------------------------------------ 主窗口
class Main(QMainWindow):
    def __init__(self):
        super().__init__()
        self.setWindowTitle(APP_NAME)
        self.resize(1500, 880)
        self.setMinimumSize(1000, 620)
        self.cfg = load_cfg()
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
        btn_dirs = QPushButton('目录设置')
        btn_dirs.clicked.connect(self.edit_dirs)
        side = QFrame()
        side.setObjectName('side')
        side.setFixedWidth(184)
        sl = QVBoxLayout(side)
        sl.setContentsMargins(10, 14, 10, 12)
        logo = QLabel('VALORANT<br><span style="font-size:12px;color:#8a96a3;font-weight:normal">精彩瞬间管理器</span>')
        logo.setObjectName('logo')
        logo.setTextFormat(Qt.RichText)
        sl.addWidget(logo)
        sl.addSpacing(10)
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
        self.nav.currentItemChanged.connect(self._nav_changed)
        sl.addWidget(self.nav, 1)
        self.side_info = QLabel('')
        self.side_info.setObjectName('sub')
        self.side_info.setWordWrap(True)
        sl.addWidget(self.side_info)
        sl.addSpacing(6)
        sl.addWidget(self.btn_scan)
        sl.addWidget(btn_dirs)

        # ---------------- 顶栏
        top = QHBoxLayout()
        top.setContentsMargins(12, 10, 12, 6)
        top.setSpacing(8)
        self.search = QLineEdit()
        self.search.setPlaceholderText('搜索英雄、地图、类型、文件名')
        self.search.setClearButtonEnabled(True)
        self.search.setMinimumWidth(200)
        self._search_timer = QTimer(self, singleShot=True, interval=220)
        self._search_timer.timeout.connect(self.apply_filters)
        self.search.textChanged.connect(lambda *_: self._search_timer.start())
        self.cb_agent = self._combo('全部英雄')
        self.cb_map = self._combo('全部地图')
        self.cb_result = self._combo('胜负不限', ['只看胜利', '只看失败'])
        self.search.setMinimumWidth(160)
        self.cb_sort = QComboBox()
        for k, label in SORTS:
            self.cb_sort.addItem(label, k)
        self.cb_sort.setCurrentIndex(max(0, [k for k, _ in SORTS].index(self.cfg['sort'])
                                         if self.cfg['sort'] in [k for k, _ in SORTS] else 0))
        self.cb_sort.currentIndexChanged.connect(self._sort_changed)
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
        top.addWidget(self.btn_grid)
        top.addWidget(self.btn_list)
        frow = QHBoxLayout()
        frow.setContentsMargins(12, 0, 12, 6)
        frow.setSpacing(8)
        for w in (self.cb_agent, self.cb_map, self.cb_result):
            frow.addWidget(w)
        frow.addStretch()
        lab = QLabel('排序')
        lab.setObjectName('sub')
        frow.addWidget(lab)
        frow.addWidget(self.cb_sort)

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
        self._sel_timer.timeout.connect(self._open_current)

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
        cl.addLayout(top)
        cl.addLayout(frow)
        cl.addWidget(self.match_bar)
        cl.addWidget(self.center_stack, 1)

        # ---------------- 播放器
        self.player = Player(self)
        self.player.vol.setValue(int(self.cfg.get('volume', 80)))
        self.player.vol.valueChanged.connect(self._vol_changed)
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

        root = QWidget()
        rlay = QHBoxLayout(root)
        rlay.setContentsMargins(0, 0, 0, 0)
        rlay.setSpacing(0)
        rlay.addWidget(side)
        rlay.addWidget(self.split, 1)
        self.setCentralWidget(root)
        self.status = self.statusBar()

        QShortcut(QKeySequence('F5'), self, self.rescan)
        QShortcut(QKeySequence('Ctrl+F'), self, lambda: (self.search.setFocus(), self.search.selectAll()))
        QShortcut(QKeySequence('Delete'), self, lambda: self._current and self.trash(self._current))

        self._restore_geometry()
        self.nav.setCurrentItem(self._nav_items['all'])
        self._show_empty('正在扫描视频…')
        QTimer.singleShot(0, self.rescan)

    # ------------------------------------------------------------ 构件
    def _add_nav_header(self, text):
        it = QListWidgetItem(text)
        it.setFlags(Qt.NoItemFlags)
        it.setForeground(QColor('#5d6b78'))
        f = it.font()
        f.setPointSizeF(max(7.0, f.pointSizeF() - 1))
        it.setFont(f)
        it.setSizeHint(QSize(0, 30))
        self.nav.addItem(it)

    def _add_nav(self, key, label):
        it = QListWidgetItem(label)
        it.setData(Qt.UserRole, key)
        it.setData(Qt.UserRole + 1, label)
        it.setSizeHint(QSize(0, 36))
        self.nav.addItem(it)
        self._nav_items[key] = it

    def _combo(self, first, items=()):
        cb = QComboBox()
        cb.addItem(first, '')
        for i in items:
            cb.addItem(i, i)
        cb.setMinimumWidth(120)
        cb.currentIndexChanged.connect(self.apply_filters)
        return cb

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
        self.auto_clip_dirs = [d for d in clip_dirs if d not in self.cfg['clip_dirs']]
        self.auto_replay_dirs = [d for d in replay_dirs if d not in self.cfg['replay_dirs']]
        self._fill_combo(self.cb_agent, self._by_count(c.agent for c in clips))
        self._fill_combo(self.cb_map, self._by_count(c.map for c in clips))
        self.apply_filters()
        self.render_replays()
        n_db = sum(1 for c in clips if c.source in ('db', 'manual'))
        total = sum(c.size for c in clips)
        self.side_info.setText('%d 个视频 · %s\n%d 个对局回放' % (len(clips), data.fmt_size(total), len(replays)))
        msg = '共 %d 个精彩瞬间（%d 个带对局信息）· %d 个对局回放' % (len(clips), n_db, len(replays))
        if not clip_dirs:
            msg += ' · 没找到视频目录，请点「目录设置」添加'
        elif data.db_errors() and not n_db:
            msg += ' · 无畏时刻记录读取失败，已按文件名识别'
        self.status.showMessage(msg)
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
        self.category = key
        if key == 'replays':
            self.center_stack.setCurrentIndex(2)
            for w in (self.cb_agent, self.cb_map, self.cb_result, self.cb_sort, self.btn_grid, self.btn_list):
                w.setEnabled(False)
            self.match_bar.hide()
            return
        for w in (self.cb_agent, self.cb_map, self.cb_result, self.cb_sort, self.btn_grid, self.btn_list):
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
        base = []
        for c in self.clips:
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
            if q and q not in ('%s %s %s %s %s' % (c.name, c.agent, c.map, c.type_name, c.mode)).lower():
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

    def _open(self, c, autoplay=True):
        self._current = c
        bits = [badge_text(c), c.agent, c.map]
        title = '  ·  '.join(b for b in bits if b) or c.name
        info = []
        if c.won is not None:
            info.append('<span style="color:%s;font-weight:bold">%s</span>' %
                        ('#3ddc97' if c.won else '#ff6b6b', '胜利' if c.won else '失败'))
        for b in (c.score, ('KDA ' + c.kda) if c.kda else '', c.mode, c.date_str,
                  data.fmt_dur(c.duration_s), c.resolution, data.fmt_size(c.size)):
            if b:
                info.append(b)
        self.player.load(c.path, title, '&nbsp;&nbsp;·&nbsp;&nbsp;'.join(info), self.thumbs.get(c.poster), autoplay)
        self.player.set_fav(c.path in self.favs)
        same = [x for x in self.clips if c.match_id and x.match_id == c.match_id]
        same.sort(key=lambda x: (-x.kills, x.type_name, x.name))
        self.player.set_same_match([(x.path, badge_text(x)) for x in same], c.path)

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
        self._vol_save = getattr(self, '_vol_save', None) or QTimer(self, singleShot=True, interval=800)
        try:
            self._vol_save.timeout.disconnect()
        except Exception:
            pass
        self._vol_save.timeout.connect(lambda: save_cfg(self.cfg))
        self._vol_save.start()

    # ------------------------------------------------------------ 右键菜单
    def clip_menu(self, pos):
        ix = self.view.indexAt(pos)
        if not ix.isValid():
            return
        c = self.view.model_.clip(ix.row())
        m = QMenu(self)
        m.addAction('播放', lambda: (self.view.setCurrentIndex(ix), self._open(c)))
        m.addAction('取消收藏' if c.path in self.favs else '收藏', lambda: self.toggle_fav(c))
        if c.match_id:
            m.addAction('只看这一场的视频', lambda: self._only_match(c.match_id))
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
            cells[5].setForeground(QColor('#8a96a3'))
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
    def edit_dirs(self):
        dlg = DirDialog(self.cfg, self.auto_clip_dirs, self.auto_replay_dirs, self)
        if dlg.exec():
            self.cfg['clip_dirs'], self.cfg['replay_dirs'] = dlg.result_dirs()
            save_cfg(self.cfg)
            self.rescan()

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
        self.cfg['geometry'] = bytes(self.saveGeometry().toHex()).decode()
        self.cfg['split'] = self.split.sizes()
        save_cfg(self.cfg)
        self.player.stop()
        if self._thread is not None and self._thread.isRunning():
            self._thread.quit()
            self._thread.wait(1500)
        super().closeEvent(e)


STYLE = """
* { font-family:'Microsoft YaHei UI','Microsoft YaHei','Segoe UI'; font-size:13px; }
QMainWindow, QWidget { background:#0f1923; color:#ece8e1; }
QFrame#side { background:#0b131b; border-right:1px solid #1b2834; }
QLabel#logo { font-size:20px; font-weight:bold; color:#ff4655; letter-spacing:2px; padding-left:6px; }
QListWidget#nav { background:transparent; border:none; outline:none; }
QListWidget#nav::item { padding-left:10px; border-radius:6px; color:#c8ccd0; }
QListWidget#nav::item:hover { background:#16222e; }
QListWidget#nav::item:selected { background:#ff4655; color:#ffffff; font-weight:bold; }
QLabel#sub { color:#8a96a3; }
QLabel#note { color:#8a96a3; padding:6px 2px 8px 2px; }
QLabel#empty { color:#8a96a3; font-size:15px; }
QLineEdit, QComboBox { background:#16222e; border:1px solid #243441; border-radius:6px; padding:6px 8px; min-height:18px; }
QLineEdit:focus, QComboBox:focus { border-color:#ff4655; }
QComboBox::drop-down { border:none; width:18px; }
QComboBox QAbstractItemView { background:#16222e; border:1px solid #243441; selection-background-color:#ff4655; outline:none; }
QComboBox:disabled, QPushButton:disabled { color:#4d5a66; }
QPushButton { background:#16222e; border:1px solid #243441; border-radius:6px; padding:6px 12px; }
QPushButton:hover { border-color:#ff4655; }
QPushButton:pressed { background:#1d2c3a; }
QPushButton#seg:checked { background:#ff4655; border-color:#ff4655; color:#fff; font-weight:bold; }
QPushButton#chip { padding:3px 10px; border-radius:11px; background:#16222e; }
QPushButton#chip:checked { background:#ff4655; border-color:#ff4655; color:#fff; }
QPushButton#ghost { border:none; background:transparent; color:#f5c451; }
QPushButton#ghost:hover { color:#ffd970; }
QListView { background:#0f1923; border:none; outline:none; }
QTableWidget { background:#111c27; alternate-background-color:#14212d; border:none; border-radius:8px; outline:none; }
QTableWidget::item { padding:0 10px; }
QTableWidget::item:selected { background:#2a1d25; color:#fff; }
QHeaderView::section { background:#0f1923; color:#8a96a3; border:none; border-bottom:1px solid #1f2d3a; padding:8px 10px; }
QWidget#playerPanel { background:#0b131b; }
QLabel#playerTitle { font-size:17px; font-weight:bold; background:transparent; }
QLabel#playerInfo { color:#8a96a3; background:transparent; }
QLabel#time { color:#c8ccd0; padding-left:6px; }
QCheckBox { spacing:6px; color:#c8ccd0; background:transparent; }
QCheckBox::indicator { width:14px; height:14px; border:1px solid #3a4d5e; border-radius:3px; background:#16222e; }
QCheckBox::indicator:checked { background:#ff4655; border-color:#ff4655; }
QPushButton#playBtn { background:#ff4655; border-color:#ff4655; min-width:44px; }
QPushButton#playBtn:hover { background:#ff5f6c; }
QSlider::groove:horizontal { height:4px; background:#243441; border-radius:2px; }
QSlider::sub-page:horizontal { background:#ff4655; border-radius:2px; }
QSlider::handle:horizontal { background:#ece8e1; width:14px; margin:-5px 0; border-radius:7px; }
QSlider::handle:horizontal:hover { background:#ffffff; }
QScrollBar:vertical { background:transparent; width:10px; margin:2px; }
QScrollBar::handle:vertical { background:#2a3a48; border-radius:4px; min-height:40px; }
QScrollBar::handle:vertical:hover { background:#3a4d5e; }
QScrollBar::add-line, QScrollBar::sub-line { height:0; width:0; }
QScrollBar::add-page, QScrollBar::sub-page { background:transparent; }
QScrollBar:horizontal { background:transparent; height:10px; margin:2px; }
QScrollBar::handle:horizontal { background:#2a3a48; border-radius:4px; min-width:40px; }
QSplitter::handle { background:#1b2834; width:1px; }
QStatusBar { background:#0b131b; color:#8a96a3; border-top:1px solid #1b2834; }
QStatusBar QLabel { background:transparent; }
QMenu { background:#16222e; border:1px solid #243441; padding:4px; }
QMenu::item { padding:6px 22px; border-radius:4px; }
QMenu::item:selected { background:#ff4655; }
QMenu::separator { height:1px; background:#243441; margin:4px 6px; }
QToolTip { background:#16222e; color:#ece8e1; border:1px solid #243441; }
QDialog { background:#0f1923; }
"""


def main():
    if hasattr(Qt, 'HighDpiScaleFactorRoundingPolicy'):
        from PySide6.QtGui import QGuiApplication
        QGuiApplication.setHighDpiScaleFactorRoundingPolicy(Qt.HighDpiScaleFactorRoundingPolicy.PassThrough)
    app = QApplication(sys.argv)
    app.setApplicationName(APP_NAME)
    app.setStyleSheet(STYLE)
    w = Main()
    w.show()
    if '--selftest' in sys.argv:
        # 打包后自检：窗口能起来、多媒体插件能加载，4 秒后自动退出
        from PySide6.QtCore import QTimer
        from PySide6.QtMultimedia import QMediaPlayer, QAudioOutput
        _p = QMediaPlayer(); _a = QAudioOutput(); _p.setAudioOutput(_a)
        QTimer.singleShot(4000, app.quit)
    sys.exit(app.exec())


if __name__ == '__main__':
    main()
