# -*- coding: utf-8 -*-
"""维护助手界面：可拖动的悬浮按钮 + 圆角对话面板。

按钮和面板都是「属于主窗口」的无边框透明小窗（Qt.Tool），而不是主窗口里的子控件：
播放器的视频画面是原生窗口，子控件叠在上面会出黑块；独立小窗不会。
它们只能在主窗口范围内拖动，主窗口移动 / 缩放 / 最小化 / 全屏时跟着处理。
"""
import json
import os
import re
import threading
import time
import webbrowser

from PySide6.QtCore import (QEasingCurve, QEvent, QObject, QPoint, QPointF, QPropertyAnimation, QRect, QRectF,
                            QSize, Qt, QTimer, QVariantAnimation, Signal)
from PySide6.QtGui import (QColor, QCursor, QFontMetrics, QLinearGradient, QPainter, QPainterPath, QPen,
                           QRadialGradient, QTextCursor, QTextDocument, QTextOption)
from PySide6.QtWidgets import (QComboBox, QFrame, QHBoxLayout, QLabel, QLineEdit,
                               QPlainTextEdit, QProgressBar, QPushButton, QScrollArea, QSizePolicy, QStackedWidget,
                               QVBoxLayout, QWidget, QApplication)

try:
    from . import agent, agent_tools, applog
    from .icons import svg_icon, svg_pixmap
except ImportError:
    from valmoments import agent, agent_tools, applog
    from valmoments.icons import svg_icon, svg_pixmap

RED = '#ff4655'
RED2 = '#c42b3c'

TOOL_NAMES = {
    'vm_status': '软件体检', 'vm_clips': '查找视频', 'vm_logs': '读取日志', 'vm_transfer': '手机互传',
    'vm_stretch': '拉伸版', 'vm_maintain': '日常维护', 'vm_config': '软件设置', 'vm_files': '文件管理', 'ls': '查看文件夹',
    'read': '读取文件', 'powershell': '运行命令', 'bash': '运行命令', 'write': '写入文件', 'edit': '修改文件',
}
ACTION_NAMES = {
    'status': '查看状态', 'queue': '查看队列', 'send': '发到手机', 'remove': '移除队列项', 'clear_done': '清除已完成',
    'restart_server': '重启服务', 'restart_tunnel': '重启隧道', 'toggle': '开关互传', 'speedtest': '测速',
    'prepare': '生成', 'test': '试转码', 'rescan': '重新扫描', 'disk_usage': '空间占用', 'clear_thumbs': '清封面缓存',
    'clear_stretch_cache': '清拉伸缓存', 'clear_upload_tmp': '清上传临时文件', 'reset_window': '重置窗口',
    'open_folder': '打开文件夹', 'get': '读取', 'set': '修改',
    'list': '列出文件', 'search': '搜索', 'info': '大小和时间', 'duplicates': '找重复', 'delete': '删除', 'move': '移动',
    'copy': '复制', 'rename': '改名', 'mkdir': '新建文件夹', 'reveal': '在资源管理器显示',
}
TOOL_ICONS = {'vm_status': 'gauge', 'vm_clips': 'film', 'vm_logs': 'file-text', 'vm_transfer': 'smartphone',
              'vm_stretch': 'film', 'vm_maintain': 'wrench', 'vm_config': 'settings', 'read': 'file-text',
              'powershell': 'terminal', 'bash': 'terminal', 'write': 'file-text', 'edit': 'file-text',
              'vm_files': 'folder', 'ls': 'folder'}

QUICK = [('gauge', '全面体检一下', '帮我全面体检一下软件：视频库、手机互传、ffmpeg、缓存和最近的错误，有问题就告诉我怎么处理。'),
         ('smartphone', '手机下载为什么慢', '手机下载视频很慢，帮我看看最近的传输速度、走的哪条线路，瓶颈在哪，怎么提速。'),
         ('copy', '找重复视频', '帮我找出视频目录里重复的视频，列出来，告诉我能省多少空间，先别删。'),
         ('trash-2', '清理缓存', '看看各个缓存占了多少空间，帮我清理掉没用的。'),
         ('refresh-cw', '扫描不到新视频', '新录的精彩瞬间没出现在列表里，帮我排查一下扫描。'),
         ('file-text', '最近有什么报错', '看看今天和昨天日志里的错误和警告，解释一下是什么问题。')]

PANEL_QSS = """
QWidget#agentRoot, QWidget#aT, QStackedWidget#aStack, QScrollArea#aScroll, QWidget#aScrollBody { background:transparent; border:none; }
QWidget#agentRoot QLabel { background:transparent; }
QLabel#aTitle { font-size:14px; font-weight:600; color:#f5f5f5; }
QLabel#aSub { font-size:11px; color:#9a9a9a; }
QLabel#aHint { font-size:12px; color:#a9a9a9; }
QLabel#aH2 { font-size:17px; font-weight:600; color:#f5f5f5; }
QLabel#aFieldLab { font-size:12px; color:#bdbdbd; }
QLabel#aMono { font-family:'Consolas','Microsoft YaHei UI'; font-size:11px; color:#cfcfcf; }
QFrame#aHeader { background:transparent; border:none; border-bottom:1px solid #333; }
QPushButton#aIconBtn { background:transparent; border:none; border-radius:8px; padding:0; min-width:30px; max-width:30px;
  min-height:30px; max-height:30px; }
QPushButton#aIconBtn:hover { background:rgba(255,255,255,0.08); }
QPushButton#aIconBtn:pressed { background:rgba(255,255,255,0.05); }
QPushButton#aClose:hover { background:rgba(255,70,85,0.18); }
QFrame#aUser { background:#3a2328; border:1px solid #5a2b33; border-radius:13px; }
QFrame#aTool { background:#262626; border:1px solid #353535; border-radius:9px; }
QFrame#aTool:hover { border-color:#454545; }
QFrame#aConfirm { background:#2d2717; border:1px solid #6b5520; border-radius:11px; }
QFrame#aError { background:#2e1d20; border:1px solid #6b2a33; border-radius:11px; }
QFrame#aCard { background:#262626; border:1px solid #343434; border-radius:12px; }
QFrame#aComposer { background:#2a2a2a; border:1px solid #3b3b3b; border-radius:14px; }
QFrame#aComposer[focus="true"] { border-color:#6a3a41; }
QPlainTextEdit#aInput { background:transparent; border:none; color:#f0f0f0; font-size:13px; padding:0;
  selection-background-color:#7a2f38; }
QPushButton#aSend { background:#c42b3c; border:none; border-radius:15px; min-width:30px; max-width:30px;
  min-height:30px; max-height:30px; padding:0; }
QPushButton#aSend:hover { background:#d63648; }
QPushButton#aSend:disabled { background:#4a3034; }
QPushButton#aSend[stop="true"] { background:#3a3a3a; }
QPushButton#aSend[stop="true"]:hover { background:#474747; }
QPushButton#aChip { background:#272727; border:1px solid #363636; border-radius:10px; color:#dedede; font-size:12px;
  padding:8px 10px; text-align:left; }
QPushButton#aChip:hover { background:#2f2f2f; border-color:#5a2f36; color:#ffffff; }
QPushButton#aPrimary { background:#c42b3c; border:1px solid #c42b3c; border-radius:9px; color:#fff; font-weight:600;
  padding:8px 18px; }
QPushButton#aPrimary:hover { background:#d63648; border-color:#d63648; }
QPushButton#aPrimary:disabled { background:#4a2a2e; border-color:#4a2a2e; color:#b09a9c; }
QPushButton#aGhost { background:#2b2b2b; border:1px solid #3d3d3d; border-radius:9px; color:#e6e6e6; padding:7px 14px; }
QPushButton#aGhost:hover { background:#343434; }
QPushButton#aSmall { background:#303030; border:1px solid #444; border-radius:7px; color:#eee; padding:4px 12px; font-size:12px; }
QPushButton#aSmall:hover { background:#3a3a3a; }
QPushButton#aAuto { background:transparent; border:1px solid #3c3c3c; border-radius:11px; color:#a8a8a8;
    padding:2px 10px 2px 8px; font-size:11px; }
QPushButton#aAuto:hover { border-color:#555; color:#d8d8d8; }
QPushButton#aAuto:checked { background:#3a1d22; border-color:#c42b3c; color:#ffb3bb; }
QPushButton#aAllow { background:#c42b3c; border:1px solid #c42b3c; border-radius:7px; color:#fff; padding:4px 14px;
  font-size:12px; font-weight:600; }
QPushButton#aAllow:hover { background:#d63648; }
QPushButton#aLink { background:transparent; border:none; color:#ff7a86; padding:2px 0; font-size:12px; text-align:left; }
QPushButton#aLink:hover { color:#ffa0a8; text-decoration:underline; }
QLineEdit#aField, QComboBox#aField { background:#232323; border:1px solid #3a3a3a; border-radius:8px; padding:6px 9px;
  color:#eee; min-height:18px; }
QLineEdit#aField:focus, QComboBox#aField:focus { border-color:#7a3a41; }
QComboBox#aField::drop-down { border:none; width:22px; }
QComboBox#aField QAbstractItemView { background:#2a2a2a; border:1px solid #3d3d3d; color:#eee; selection-background-color:#3d3d3d; }
QCheckBox { color:#dcdcdc; font-size:12px; spacing:7px; background:transparent; }
QCheckBox::indicator { width:14px; height:14px; border:1px solid #5a5a5a; border-radius:4px; background:#262626; }
QCheckBox::indicator:checked { background:#c42b3c; border-color:#c42b3c; }
QProgressBar#aBar { background:#333; border:none; border-radius:3px; max-height:6px; min-height:6px; }
QProgressBar#aBar::chunk { background:qlineargradient(x1:0,y1:0,x2:1,y2:0, stop:0 #ff4655, stop:1 #ff8a5c); border-radius:3px; }
QScrollBar:vertical { background:transparent; width:8px; margin:2px; }
QScrollBar::handle:vertical { background:#3e3e3e; border-radius:3px; min-height:30px; }
QScrollBar::handle:vertical:hover { background:#4e4e4e; }
QScrollBar::add-line:vertical, QScrollBar::sub-line:vertical { height:0; }
QScrollBar::add-page:vertical, QScrollBar::sub-page:vertical { background:transparent; }
"""


def _icon_btn(name, tip, color='#cfcfcf', size=17, obj='aIconBtn'):
    b = QPushButton()
    b.setObjectName(obj)
    b.setIcon(svg_icon(name, color, size))
    b.setIconSize(QSize(size, size))
    b.setToolTip(tip)
    b.setCursor(Qt.PointingHandCursor)
    b.setFocusPolicy(Qt.NoFocus)
    return b


def _label(text='', obj=None, wrap=True, select=False):
    l = QLabel(text)
    if obj:
        l.setObjectName(obj)
    l.setWordWrap(wrap)
    if select:
        l.setTextInteractionFlags(Qt.TextSelectableByMouse | Qt.LinksAccessibleByMouse)
    return l


def _paint_logo(p, rect, busy_angle=None):
    """红色渐变圆 + 白色闪光星。"""
    p.setRenderHint(QPainter.Antialiasing)
    g = QLinearGradient(rect.topLeft(), rect.bottomRight())
    g.setColorAt(0, QColor('#ff5d69'))
    g.setColorAt(1, QColor('#b8233a'))
    p.setPen(Qt.NoPen)
    p.setBrush(g)
    p.drawEllipse(rect)
    hl = QRadialGradient(rect.center().x() - rect.width() * 0.18, rect.top() + rect.height() * 0.2, rect.width() * 0.6)
    hl.setColorAt(0, QColor(255, 255, 255, 70))
    hl.setColorAt(1, QColor(255, 255, 255, 0))
    p.setBrush(hl)
    p.drawEllipse(rect)
    s = rect.width() * 0.54
    pm = svg_pixmap('sparkles', '#ffffff', int(round(s)), p.device().devicePixelRatioF() if p.device() else 1.0)
    p.drawPixmap(QRectF(rect.center().x() - s / 2, rect.center().y() - s / 2, s, s), pm, QRectF(pm.rect()))
    if busy_angle is not None:
        pen = QPen(QColor(255, 255, 255, 230), max(2.0, rect.width() * 0.055))
        pen.setCapStyle(Qt.RoundCap)
        p.setPen(pen)
        p.setBrush(Qt.NoBrush)
        r = rect.adjusted(rect.width() * 0.07, rect.width() * 0.07, -rect.width() * 0.07, -rect.width() * 0.07)
        p.drawArc(r, int(-busy_angle * 16), int(100 * 16))


# ====================================================================== 后台控制

class AgentController(QObject):
    """管安装、pi 进程、桥接口。所有后台回调都转成信号回到界面线程。"""
    stateChanged = Signal(str, str)      # state, 说明
    record = Signal(dict)
    installStep = Signal(str, float)
    installDone = Signal(bool, str)
    exited = Signal(int, str)
    attention = Signal()            # 需要用户确认时，面板没开就弹出来

    def __init__(self, main):
        super().__init__(main)
        self.main = main
        agent.set_logger(applog.log)
        self.tools = agent_tools.Tools(main)
        self.bridge = agent.Bridge(self.tools.handle)
        self.client = agent.PiClient(lambda r: self.record.emit(r), lambda c, e: self.exited.emit(c, e))
        self.state = 'idle'
        self.detail = ''
        self._install_cancel = False
        self._installing = False
        self.exited.connect(self._on_exit)
        self.record.connect(self._on_record)
        self.open_settings = lambda: None      # 面板创建后替换

    @property
    def cfg(self):
        return self.main.cfg

    def installed(self):
        return agent.installed()

    def configured(self):
        pid = self.cfg.get('agent_provider')
        if not pid:
            return False
        if pid == 'custom' and not self.cfg.get('agent_base_url'):
            return False
        if pid == 'magpie':
            return bool(self.cfg.get('agent_model'))
        return bool(self.cfg.get('agent_key_' + pid)) and bool(self.cfg.get('agent_model'))

    def model_label(self):
        pid = self.cfg.get('agent_provider') or ''
        name = agent.provider(pid)[1].split('（')[0] if pid else ''
        return '%s · %s' % (name, self.cfg.get('agent_model') or '')

    def _set(self, state, detail=''):
        self.state, self.detail = state, detail
        self.stateChanged.emit(state, detail)

    # ---- 安装
    def install(self):
        if self._installing:
            return
        self._installing = True
        self._install_cancel = False
        self._set('installing', '')

        def work():
            try:
                agent.Installer(step=lambda t, f=None: self.installStep.emit(t, -1.0 if f is None else float(f)),
                                cancel=lambda: self._install_cancel, proxy=self.cfg.get('agent_proxy', '')).run()
                self.installDone.emit(True, '')
            except InterruptedError:
                self.installDone.emit(False, '已取消')
            except Exception as ex:
                applog.log.warning('维护助手安装失败：%s', ex)
                self.installDone.emit(False, str(ex))
            finally:
                self._installing = False
        threading.Thread(target=work, daemon=True).start()

    def cancel_install(self):
        self._install_cancel = True

    # ---- 运行
    def ensure_started(self):
        if self.client.alive:
            return True
        if not (self.installed() and self.configured()):
            return False
        try:
            url = self.bridge.start()
            self._set('starting', '正在启动…')
            md = agent_tools.managed_dirs(self.main)
            self.client.start(self.cfg, url, self.bridge.token, agent_tools.paths_text(self.main),
                              md['视频'] + md['回放'] + md['软件'])
            self.client.send({'type': 'get_state', 'id': 'boot'})
            return True
        except Exception as ex:
            applog.log.warning('维护助手启动失败：%s', ex)
            self._set('error', str(ex))
            return False

    def restart(self):
        self.client.stop(2.0)
        self._set('idle', '')
        return self.ensure_started()

    def shutdown(self):
        try:
            self.client.stop(2.0)
        except Exception:
            pass
        self.bridge.stop()

    def prompt(self, text):
        if not self.ensure_started():
            return False
        self.client.send({'type': 'prompt', 'message': text})
        self._set('busy', '正在思考…')
        return True

    def abort(self):
        if self.client.alive:
            self.client.send({'type': 'abort'})

    def new_chat(self):
        if self.client.alive:
            if self.state == 'busy':
                self.client.send({'type': 'abort'})
            self.client.send({'type': 'new_session'})

    def respond(self, rid, **payload):
        if self.client.alive:
            d = {'type': 'extension_ui_response', 'id': rid}
            d.update(payload)
            self.client.send(d)

    def _on_record(self, r):
        t = r.get('type')
        if t == 'response' and r.get('id') == 'boot':
            if r.get('success'):
                self._set('ready', '')
            else:
                self._set('error', r.get('error') or '启动失败')
        elif t == 'agent_start':
            if self.state != 'busy':
                self._set('busy', '正在思考…')
        elif t == 'tool_execution_start':
            self._set('busy', '正在%s…' % TOOL_NAMES.get(r.get('toolName'), '操作'))
        elif t == 'extension_ui_request' and r.get('method') == 'confirm':
            self._set('busy', '等你确认')
        elif t == 'agent_settled':
            self._set('ready', '')

    def _on_exit(self, code, err):
        if err:
            self._set('error', '助手进程退出了')
        else:
            self._set('idle', '')


# ====================================================================== 拖动

class _DragPump(QObject):
    """拖动小窗：不按每个鼠标事件挪窗口（快速拖动时事件堆积、窗口落后于鼠标），
    而是按屏幕刷新节奏直接读当前鼠标位置，一步到位挪过去。"""

    def __init__(self, win, clamp, moved):
        super().__init__(win)
        self.win, self.clamp, self.moved = win, clamp, moved
        self.g0 = self.p0 = None
        self.t = QTimer(self)
        self.t.setTimerType(Qt.PreciseTimer)
        self.t.setInterval(7)
        self.t.timeout.connect(self.step)

    def begin(self, g0, p0):
        if self.g0 is None:
            # 拖动中鼠标可能跑出小窗，用全局光标；Windows 原生「移动」光标（Qt 自带的握拳手是位图，糊）
            QApplication.setOverrideCursor(Qt.SizeAllCursor)
        self.g0, self.p0 = g0, p0
        self.t.start()
        self.step()

    def step(self):
        if self.g0 is None:
            return
        target = self.clamp(self.p0 + QCursor.pos() - self.g0)
        if target != self.win.pos():
            self.win.move(target)
            self.moved()

    def end(self):
        if self.g0 is not None:
            self.step()
            QApplication.restoreOverrideCursor()
        self.g0 = None
        self.t.stop()


# ====================================================================== 悬浮按钮

class FloatingButton(QWidget):
    clicked = Signal()
    moved = Signal()

    VIS = 52        # 圆的直径
    PAD = 8         # 留给阴影

    def __init__(self, owner):
        super().__init__(owner, Qt.Tool | Qt.FramelessWindowHint | Qt.NoDropShadowWindowHint)
        self.setAttribute(Qt.WA_TranslucentBackground)
        self.setAttribute(Qt.WA_ShowWithoutActivating)
        self.setFocusPolicy(Qt.NoFocus)
        s = self.VIS + self.PAD * 2
        self.setFixedSize(s, s)
        self.setCursor(Qt.PointingHandCursor)
        self.setToolTip('维护助手（可拖动）')
        self.bounds = QRect()
        self._press = None
        self._drag = False
        self._hover = 0.0
        self._down = False
        self.state = 'idle'
        self._angle = 0.0
        self._spin = QVariantAnimation(self, startValue=0.0, endValue=360.0, duration=1100, loopCount=-1)
        self._spin.valueChanged.connect(self._spin_step)
        self._hov = QVariantAnimation(self, duration=140)
        self._hov.valueChanged.connect(lambda v: (setattr(self, '_hover', float(v)), self.update()))
        self._pump = _DragPump(self, self.clamp, self.moved.emit)

    def _spin_step(self, v):
        self._angle = float(v)
        self.update()

    def set_state(self, state):
        self.state = state
        busy = state in ('busy', 'starting', 'installing')
        if busy and self._spin.state() != QVariantAnimation.Running:
            self._spin.start()
        elif not busy:
            self._spin.stop()
        self.update()

    # ---- 画
    def paintEvent(self, _e):
        p = QPainter(self)
        p.setRenderHint(QPainter.Antialiasing)
        c = QRectF(self.PAD, self.PAD, self.VIS, self.VIS)
        k = 1.0 + 0.05 * self._hover - (0.04 if self._down else 0)
        c = QRectF(c.center().x() - c.width() * k / 2, c.center().y() - c.height() * k / 2, c.width() * k, c.height() * k)
        # 柔和阴影
        for i in range(6, 0, -1):
            a = int(10 + (6 - i) * 7)
            p.setPen(Qt.NoPen)
            p.setBrush(QColor(0, 0, 0, a // 2))
            p.drawEllipse(c.adjusted(-i * 0.9, -i * 0.9 + 2.5, i * 0.9, i * 0.9 + 2.5))
        busy = self.state in ('busy', 'starting', 'installing')
        _paint_logo(p, c, self._angle if busy else None)
        if self._hover > 0:
            p.setPen(QPen(QColor(255, 255, 255, int(60 * self._hover)), 1.2))
            p.setBrush(Qt.NoBrush)
            p.drawEllipse(c.adjusted(0.6, 0.6, -0.6, -0.6))
        dot = {'ready': '#4cc38a', 'busy': '#f5c451', 'starting': '#f5c451', 'error': '#ff6b6b',
               'installing': '#f5c451'}.get(self.state)
        if dot:
            r = QRectF(c.right() - 13, c.top() + 1, 12, 12)
            p.setPen(QPen(QColor('#202020'), 2.2))
            p.setBrush(QColor(dot))
            p.drawEllipse(r)
        p.end()

    # ---- 鼠标：短按 = 点击，按住挪动 = 拖动
    def enterEvent(self, e):
        self._hov.stop()
        self._hov.setStartValue(self._hover)
        self._hov.setEndValue(1.0)
        self._hov.start()

    def leaveEvent(self, e):
        if self._drag:      # 拖动中鼠标跑到圆外面不算离开
            return
        self._hov.stop()
        self._hov.setStartValue(self._hover)
        self._hov.setEndValue(0.0)
        self._hov.start()

    def mousePressEvent(self, e):
        if e.button() == Qt.LeftButton:
            self._press = (e.globalPosition().toPoint(), self.pos())
            self._drag = False
            self._down = True
            self.update()

    def mouseMoveEvent(self, e):
        if not self._press:
            return
        g0, p0 = self._press
        d = e.globalPosition().toPoint() - g0
        if not self._drag and d.manhattanLength() > 4:
            self._drag = True
            self.grabMouse()
            self._pump.begin(g0, p0)

    def mouseReleaseEvent(self, e):
        if e.button() != Qt.LeftButton:
            return
        was = self._drag
        if was:
            self._pump.end()
            self.releaseMouse()
        self._press = None
        self._drag = False
        self._down = False
        self.setCursor(Qt.PointingHandCursor)
        self.update()
        if was:
            self.moved.emit()
        else:
            self.clicked.emit()

    def clamp(self, pos):
        b = self.bounds
        if b.isNull():
            return pos
        x = max(b.left() - self.PAD, min(pos.x(), b.right() - self.VIS - self.PAD))
        y = max(b.top() - self.PAD, min(pos.y(), b.bottom() - self.VIS - self.PAD))
        return QPoint(x, y)


# ====================================================================== 对话里的各种块

class TypingDots(QWidget):
    def __init__(self):
        super().__init__()
        self.setFixedSize(46, 22)
        self._t = 0.0
        self._a = QVariantAnimation(self, startValue=0.0, endValue=1.0, duration=1200, loopCount=-1)
        self._a.valueChanged.connect(lambda v: (setattr(self, '_t', float(v)), self.update()))

    def showEvent(self, e):
        self._a.start()

    def hideEvent(self, e):
        self._a.stop()

    def paintEvent(self, _e):
        import math
        p = QPainter(self)
        p.setRenderHint(QPainter.Antialiasing)
        p.setPen(Qt.NoPen)
        for i in range(3):
            ph = (self._t - i * 0.15) % 1.0
            k = 0.5 + 0.5 * math.sin(ph * math.pi * 2)
            p.setBrush(QColor(255, 255, 255, int(70 + 150 * k)))
            r = 3.0 + 1.0 * k
            p.drawEllipse(QPointF(10 + i * 12, 11 - 2.5 * k), r, r)
        p.end()


class UserMsg(QWidget):
    def __init__(self, text):
        super().__init__()
        h = QHBoxLayout(self)
        h.setContentsMargins(40, 2, 0, 2)
        h.addStretch()
        f = QFrame()
        f.setObjectName('aUser')
        v = QVBoxLayout(f)
        v.setContentsMargins(12, 8, 12, 8)
        l = _label(soft_wrap(text), select=True)
        l.setStyleSheet('color:#f6f6f6; font-size:13px;')
        v.addWidget(l)
        h.addWidget(f, 0, Qt.AlignRight)
        f.setMaximumWidth(300)


class MdText(QLabel):
    """助手的文字：Markdown 渲染（段落间留空、行距舒展），可选中复制。流式输出时最多 60ms 重排一次。"""

    def __init__(self):
        super().__init__()
        self.setObjectName('aMd')
        self.setWordWrap(True)
        self.setTextFormat(Qt.RichText)
        self.setTextInteractionFlags(Qt.TextSelectableByMouse | Qt.LinksAccessibleByMouse)
        self.setOpenExternalLinks(True)
        self.setStyleSheet('color:#e9e9e9; font-size:13px;')
        self.raw = ''
        self._t = QTimer(self, singleShot=True, interval=60)
        self._t.timeout.connect(self._render)

    def append(self, s):
        self.raw += s
        if not self._t.isActive():
            self._t.start()

    def set_raw(self, s):
        self.raw = s
        self._t.stop()
        self._render()

    def _render(self):
        self.setText(md_html(self.raw))


class ThinkBlock(QWidget):
    def __init__(self):
        super().__init__()
        v = QVBoxLayout(self)
        v.setContentsMargins(0, 0, 0, 0)
        v.setSpacing(2)
        self.btn = QPushButton('  思考过程')
        self.btn.setObjectName('aLink')
        self.btn.setStyleSheet('color:#8f8f8f;')
        self.btn.setIcon(svg_icon('chevron-right', '#8f8f8f', 12))
        self.btn.setCursor(Qt.PointingHandCursor)
        self.btn.clicked.connect(self._toggle)
        self.text = _label('', select=True)
        self.text.setStyleSheet('color:#8a8a8a; font-size:12px; border-left:2px solid #3a3a3a; padding-left:8px;')
        self.text.hide()
        v.addWidget(self.btn, 0, Qt.AlignLeft)
        v.addWidget(self.text)
        self.raw = ''

    def append(self, s):
        self.raw += s
        self.text.setText(self.raw[-4000:])

    def _toggle(self):
        on = not self.text.isVisible()
        self.text.setVisible(on)
        self.btn.setIcon(svg_icon('chevron-down' if on else 'chevron-right', '#8f8f8f', 12))


class ToolCard(QFrame):
    def __init__(self, name, args):
        super().__init__()
        self.setObjectName('aTool')
        self.setCursor(Qt.PointingHandCursor)
        self.t0 = time.time()
        v = QVBoxLayout(self)
        v.setContentsMargins(10, 7, 10, 7)
        v.setSpacing(6)
        row = QHBoxLayout()
        row.setSpacing(8)
        ic = QLabel()
        ic.setPixmap(svg_pixmap(TOOL_ICONS.get(name, 'wrench'), '#b9b9b9', 14, self.devicePixelRatioF()))
        title = TOOL_NAMES.get(name, name)
        act = (args or {}).get('action') if isinstance(args, dict) else None
        if act:
            title += ' · ' + ACTION_NAMES.get(str(act), str(act))
        if name in ('powershell', 'bash') and isinstance(args, dict):
            title += ' · ' + str(args.get('command', ''))[:36].replace('\n', ' ')
        if name in ('read', 'write', 'edit') and isinstance(args, dict):
            title += ' · ' + os.path.basename(str(args.get('path', '')))
        self.title = _label(title, wrap=False)
        self.title.setStyleSheet('color:#d6d6d6; font-size:12px;')
        self.state = _label('', wrap=False)
        self.state.setStyleSheet('color:#8f8f8f; font-size:11px;')
        self.st_icon = QLabel()
        self.spin = TypingDots()
        self.spin.setFixedSize(40, 16)
        row.addWidget(ic)
        row.addWidget(self.title, 1)
        row.addWidget(self.spin)
        row.addWidget(self.state)
        row.addWidget(self.st_icon)
        v.addLayout(row)
        self.detail = _label('', obj='aMono', select=True)
        self.detail.hide()
        v.addWidget(self.detail)
        self.args = args
        self.result = ''

    def finish(self, result, is_error, ms=None):
        self.spin.hide()
        sec = (ms / 1000.0) if isinstance(ms, (int, float)) else (time.time() - self.t0)
        self.state.setText('%.1f 秒' % sec if sec >= 0.1 else '<0.1 秒')
        self.st_icon.setPixmap(svg_pixmap('circle-alert' if is_error else 'check', '#ff6b6b' if is_error else '#4cc38a',
                                          14, self.devicePixelRatioF()))
        self.result = result
        a = json.dumps(self.args, ensure_ascii=False) if self.args else ''
        txt = ('参数：%s\n\n' % a if a and a != '{}' else '') + (result or '')
        lines = txt.splitlines()
        if len(lines) > 24:
            txt = '\n'.join(lines[:24]) + '\n…'
        self.detail.setText(soft_wrap(txt[:3000]))

    def mousePressEvent(self, e):
        if self.detail.text():
            self.detail.setVisible(not self.detail.isVisible())


class ConfirmCard(QFrame):
    decided = Signal(bool)
    allowAll = Signal()

    def __init__(self, title, message):
        super().__init__()
        self.setObjectName('aConfirm')
        v = QVBoxLayout(self)
        v.setContentsMargins(12, 10, 12, 10)
        v.setSpacing(7)
        row = QHBoxLayout()
        ic = QLabel()
        ic.setPixmap(svg_pixmap('shield-check', '#f5c451', 15, self.devicePixelRatioF()))
        t = _label('需要你确认：' + (title or '操作'))
        t.setStyleSheet('color:#f5d98a; font-size:12px; font-weight:600;')
        row.addWidget(ic)
        row.addWidget(t, 1)
        v.addLayout(row)
        if message:
            m = _label(soft_wrap(message), obj='aMono', select=True)
            m.setStyleSheet('background:#211d12; border-radius:7px; padding:6px 8px; color:#e2d6b8;')
            v.addWidget(m)
        self.btns = QHBoxLayout()
        self.always = QPushButton('允许，以后都不问')
        self.always.setObjectName('aSmall')
        self.always.setCursor(Qt.PointingHandCursor)
        self.always.setToolTip('打开「不用问我」：之后的命令和文件改动直接执行（系统目录、危险命令仍会问）')
        self.always.clicked.connect(lambda: (self.allowAll.emit(), self._done(True)))
        self.btns.addWidget(self.always)
        self.btns.addStretch()
        self.no = QPushButton('拒绝')
        self.no.setObjectName('aSmall')
        self.yes = QPushButton('允许')
        self.yes.setObjectName('aAllow')
        for b in (self.no, self.yes):
            b.setCursor(Qt.PointingHandCursor)
        self.no.clicked.connect(lambda: self._done(False))
        self.yes.clicked.connect(lambda: self._done(True))
        self.btns.addWidget(self.no)
        self.btns.addWidget(self.yes)
        v.addLayout(self.btns)
        self.res = _label('', wrap=False)
        self.res.hide()
        v.addWidget(self.res)

    def _done(self, ok):
        self.no.hide()
        self.yes.hide()
        self.always.hide()
        self.res.setText('✓ 已允许' if ok else '✕ 已拒绝')
        self.res.setStyleSheet('color:%s; font-size:12px;' % ('#4cc38a' if ok else '#ff8a8a'))
        self.res.show()
        self.decided.emit(ok)

    def expire(self):
        if self.yes.isVisible():
            self.no.hide()
            self.yes.hide()
            self.always.hide()
            self.res.setText('已超时')
            self.res.setStyleSheet('color:#8f8f8f; font-size:12px;')
            self.res.show()


class ChoiceCard(QFrame):
    chosen = Signal(str)

    def __init__(self, title, options):
        super().__init__()
        self.setObjectName('aConfirm')
        v = QVBoxLayout(self)
        v.setContentsMargins(12, 10, 12, 10)
        t = _label(title or '请选择')
        t.setStyleSheet('color:#f5d98a; font-size:12px; font-weight:600;')
        v.addWidget(t)
        self.bs = []
        for o in options[:8]:
            b = QPushButton(str(o))
            b.setObjectName('aSmall')
            b.setCursor(Qt.PointingHandCursor)
            b.clicked.connect(lambda _=False, o=o: self._pick(str(o)))
            v.addWidget(b)
            self.bs.append(b)

    def _pick(self, o):
        for b in self.bs:
            b.setEnabled(False)
        self.chosen.emit(o)


class NoticeCard(QFrame):
    def __init__(self, text, kind='error', button=None, on_click=None):
        super().__init__()
        self.setObjectName('aError' if kind == 'error' else 'aCard')
        h = QHBoxLayout(self)
        h.setContentsMargins(12, 9, 10, 9)
        h.setSpacing(8)
        ic = QLabel()
        ic.setPixmap(svg_pixmap('circle-alert', '#ff7b7b' if kind == 'error' else '#a9a9a9', 15, self.devicePixelRatioF()))
        h.addWidget(ic, 0, Qt.AlignTop)
        l = _label(soft_wrap(text), select=True)
        l.setStyleSheet('color:%s; font-size:12px;' % ('#ffc9c9' if kind == 'error' else '#cfcfcf'))
        col = QVBoxLayout()
        col.setSpacing(8)
        col.addWidget(l)
        if button:
            b = QPushButton(button)
            b.setObjectName('aSmall')
            b.setCursor(Qt.PointingHandCursor)
            if on_click:
                b.clicked.connect(lambda *_: on_click())
            col.addWidget(b, 0, Qt.AlignLeft)
        h.addLayout(col, 1)


class AssistantMsg(QWidget):
    """一轮助手回复：文字块、思考块按 contentIndex 排列。"""

    def __init__(self):
        super().__init__()
        self.v = QVBoxLayout(self)
        self.v.setContentsMargins(0, 2, 18, 2)
        self.v.setSpacing(6)
        self.blocks = {}

    def block(self, idx, kind):
        b = self.blocks.get(idx)
        if b is None:
            b = MdText() if kind == 'text' else ThinkBlock()
            self.blocks[idx] = b
            self.v.addWidget(b)
        return b

    def has_text(self):
        return any(isinstance(b, MdText) and b.raw.strip() for b in self.blocks.values())


# ====================================================================== 面板里的三页

class ChatPage(QWidget):
    send = Signal(str)
    stop = Signal()
    autoChanged = Signal(bool)

    def __init__(self):
        super().__init__()
        v = QVBoxLayout(self)
        v.setContentsMargins(0, 0, 0, 0)
        v.setSpacing(0)
        self.scroll = QScrollArea()
        self.scroll.setObjectName('aScroll')
        self.scroll.setWidgetResizable(True)
        self.scroll.setHorizontalScrollBarPolicy(Qt.ScrollBarAlwaysOff)
        self.body = QWidget()
        self.body.setObjectName('aScrollBody')
        self.lay = QVBoxLayout(self.body)
        self.lay.setContentsMargins(16, 14, 12, 10)
        self.lay.setSpacing(10)
        self.lay.addStretch(1)
        self.scroll.setWidget(self.body)
        self.scroll.viewport().setObjectName('aT')
        self.scroll.viewport().installEventFilter(self)     # 内容宽度跟可视区走，不许被长文字撑宽
        QApplication.clipboard().dataChanged.connect(self._clean_clip)
        v.addWidget(self.scroll, 1)
        self.scroll.verticalScrollBar().rangeChanged.connect(self._range)
        self._stick = True
        self.scroll.verticalScrollBar().valueChanged.connect(self._val)

        self.welcome = self._make_welcome()
        self.lay.insertWidget(0, self.welcome)

        # 输入框
        wrap = QWidget()
        wrap.setObjectName('aT')
        wl = QVBoxLayout(wrap)
        wl.setContentsMargins(12, 6, 12, 12)
        self.composer = QFrame()
        self.composer.setObjectName('aComposer')
        cl = QHBoxLayout(self.composer)
        cl.setContentsMargins(12, 7, 7, 7)
        cl.setSpacing(6)
        self.input = QPlainTextEdit()
        self.input.setObjectName('aInput')
        self.input.setPlaceholderText('说说遇到的问题，比如「手机下载很慢」…')
        self.input.setWordWrapMode(QTextOption.WrapAtWordBoundaryOrAnywhere)
        self.input.setVerticalScrollBarPolicy(Qt.ScrollBarAlwaysOff)
        self.input.setHorizontalScrollBarPolicy(Qt.ScrollBarAlwaysOff)
        self.input.textChanged.connect(self._grow)
        self.input.document().documentLayout().documentSizeChanged.connect(lambda _s: self._grow())
        self.input.installEventFilter(self)
        self.btn = QPushButton()
        self.btn.setObjectName('aSend')
        self.btn.setCursor(Qt.PointingHandCursor)
        self.btn.setIcon(svg_icon('arrow-up', '#ffffff', 16))
        self.btn.setIconSize(QSize(16, 16))
        self.btn.clicked.connect(self._click)
        cl.addWidget(self.input, 1)
        cl.addWidget(self.btn, 0, Qt.AlignBottom)
        wl.addWidget(self.composer)
        foot = QHBoxLayout()
        foot.setContentsMargins(2, 0, 2, 0)
        foot.setSpacing(8)
        self.auto_btn = QPushButton(' 不用问我')
        self.auto_btn.setObjectName('aAuto')
        self.auto_btn.setCheckable(True)
        self.auto_btn.setCursor(Qt.PointingHandCursor)
        self.auto_btn.setIcon(svg_icon('zap', '#a8a8a8', 12))
        self.auto_btn.setIconSize(QSize(12, 12))
        self.auto_btn.setToolTip('打开后，运行命令、改文件、删文件（进回收站）都直接执行，不再弹确认。\n'
                                 '系统目录、整个磁盘和格式化之类的危险命令仍然会先问。')
        self.auto_btn.toggled.connect(self._auto_toggled)
        foot.addWidget(self.auto_btn)
        foot.addStretch()
        hint = _label('Enter 发送 · Shift+Enter 换行', obj='aSub', wrap=False)
        foot.addWidget(hint)
        wl.addLayout(foot)
        v.addWidget(wrap)
        self.running = False
        self._grow()
        self.cur = None          # 当前 AssistantMsg
        self.tools = {}          # toolCallId -> ToolCard
        self.confirms = {}       # request id -> card
        self.typing = None

    def _make_welcome(self):
        w = QWidget()
        w.setObjectName('aT')
        v = QVBoxLayout(w)
        v.setContentsMargins(2, 10, 2, 4)
        v.setSpacing(10)
        logo = _Logo(46)
        v.addWidget(logo, 0, Qt.AlignLeft)
        t = _label('有什么要我帮忙？', obj='aH2')
        v.addWidget(t)
        s = _label('我能帮你管理视频文件（查找、查重、删除到回收站、移动、改名），检查手机互传、拉伸转码、缓存和日志，做日常维护和小修小补。'
                   '需要改软件本身的大问题，我会整理好问题描述，你再找开发者。', obj='aHint')
        v.addWidget(s)
        grid = QVBoxLayout()
        grid.setSpacing(7)
        for i in range(0, len(QUICK), 2):
            row = QHBoxLayout()
            row.setSpacing(7)
            for icon, label, text in QUICK[i:i + 2]:
                b = QPushButton('  ' + label)
                b.setObjectName('aChip')
                b.setIcon(svg_icon(icon, '#ff7a86', 14))
                b.setIconSize(QSize(14, 14))
                b.setCursor(Qt.PointingHandCursor)
                b.setSizePolicy(QSizePolicy.Expanding, QSizePolicy.Fixed)
                b.clicked.connect(lambda _=False, t=text: self.send.emit(t))
                row.addWidget(b)
            grid.addLayout(row)
        v.addSpacing(4)
        v.addLayout(grid)
        return w

    # ---- 输入
    def _auto_toggled(self, on):
        self.auto_btn.setIcon(svg_icon('zap', '#ff8a96' if on else '#a8a8a8', 12))
        self.autoChanged.emit(on)

    def set_auto(self, on):
        if self.auto_btn.isChecked() != on:
            self.auto_btn.blockSignals(True)
            self.auto_btn.setChecked(on)
            self.auto_btn.blockSignals(False)
            self.auto_btn.setIcon(svg_icon('zap', '#ff8a96' if on else '#a8a8a8', 12))

    def _clean_clip(self):
        """复制出去的文字去掉为换行插的零宽空格。"""
        cb = QApplication.clipboard()
        t = cb.text()
        if ZW in t:
            cb.setText(t.replace(ZW, ''))

    def eventFilter(self, o, e):
        if o is self.scroll.viewport() and e.type() == QEvent.Resize:
            self.body.setMaximumWidth(e.size().width())
            return False
        if o is getattr(self, 'input', None):
            if e.type() == QEvent.KeyPress and e.key() in (Qt.Key_Return, Qt.Key_Enter) \
                    and not (e.modifiers() & Qt.ShiftModifier):
                self._click()
                return True
            if e.type() in (QEvent.FocusIn, QEvent.FocusOut):
                self.composer.setProperty('focus', e.type() == QEvent.FocusIn)
                self.composer.style().unpolish(self.composer)
                self.composer.style().polish(self.composer)
        return super().eventFilter(o, e)

    def _grow(self):
        """输入框随内容长高（最多 6 行）。按排版后的真实像素高度算：中文用的回退字体行高比主字体大，
        按 lineSpacing × 行数算会偏矮，第一行被顶出可视区。"""
        ed = self.input
        doc = ed.document()
        lay = doc.documentLayout()
        fm = QFontMetrics(ed.font())
        content = 0.0
        line_px = 0.0
        b = doc.begin()
        while b.isValid():
            r = lay.blockBoundingRect(b)
            content += r.height()
            n = max(1, b.layout().lineCount()) if b.layout() else 1
            line_px = max(line_px, r.height() / n)
            b = b.next()
        line_px = max(line_px, fm.lineSpacing())
        m = ed.contentsMargins()
        extra = doc.documentMargin() * 2 + m.top() + m.bottom() + ed.frameWidth() * 2
        one = line_px + extra
        h = int(round(max(one, min(content + extra, line_px * 6 + extra)))) + 1
        if ed.height() != h:
            ed.setFixedHeight(h)
        sb = ed.verticalScrollBar()
        if content + extra <= h + 0.5:
            sb.setValue(0)          # 放得下就从第一行开始显示
        else:
            ed.ensureCursorVisible()
        self.btn.setEnabled(self.running or bool(ed.toPlainText().strip()))

    def _click(self):
        if self.running:
            self.stop.emit()
            return
        t = self.input.toPlainText().strip()
        if not t:
            return
        self.input.clear()
        self.send.emit(t)

    def set_running(self, on):
        self.running = on
        self.btn.setProperty('stop', on)
        self.btn.setIcon(svg_icon('square-fill' if on else 'arrow-up', '#ffffff', 14 if on else 16))
        self.btn.setToolTip('停止' if on else '发送')
        self.btn.style().unpolish(self.btn)
        self.btn.style().polish(self.btn)
        self._grow()
        if not on:
            self._typing(False)

    # ---- 滚动：在底部时自动跟随
    def _val(self, v):
        sb = self.scroll.verticalScrollBar()
        self._stick = v >= sb.maximum() - 30

    def _range(self, _a, b):
        if self._stick:
            self.scroll.verticalScrollBar().setValue(b)

    def _add(self, w, stretch_left=False):
        self.welcome.hide()
        self.lay.insertWidget(self.lay.count() - 1, w)
        self._stick = True
        return w

    def _typing(self, on):
        if on:
            if self.typing is None:
                self.typing = TypingDots()
                self._add(self.typing)
            else:
                self.lay.removeWidget(self.typing)
                self.lay.insertWidget(self.lay.count() - 1, self.typing)
            self.typing.show()
        elif self.typing is not None:
            self.typing.hide()

    # ---- 对外
    def clear(self):
        for i in reversed(range(self.lay.count())):
            w = self.lay.itemAt(i).widget()
            if w is not None and w is not self.welcome:
                w.setParent(None)
                w.deleteLater()
        self.typing = None
        self.cur = None
        self.tools.clear()
        self.confirms.clear()
        self.welcome.show()

    def add_user(self, text):
        self._add(UserMsg(text))
        self.cur = None
        self._typing(True)

    def add_notice(self, text, kind='error', button=None, on_click=None):
        self._typing(False)
        return self._add(NoticeCard(text, kind, button, on_click))

    def add_note(self, text):
        l = _label(text, obj='aSub')
        l.setAlignment(Qt.AlignCenter)
        return self._add(l)

    def handle(self, r, ctrl):
        """处理 pi 发来的一条记录。ctrl=AgentController（用来回复确认）。"""
        t = r.get('type')
        if t == 'message_start' and (r.get('message') or {}).get('role') == 'assistant':
            self.cur = None
        elif t == 'message_update':
            e = r.get('assistantMessageEvent') or {}
            et = e.get('type', '')
            if et in ('text_start', 'text_delta', 'text_end', 'thinking_start', 'thinking_delta', 'thinking_end'):
                if self.cur is None:
                    self.cur = self._add(AssistantMsg())
                    self._typing(False)
                kind = 'text' if et.startswith('text') else 'think'
                b = self.cur.block(e.get('contentIndex', 0), kind)
                if et.endswith('_delta'):
                    b.append(e.get('delta', ''))
                elif et.endswith('_end') and isinstance(e.get('content'), str) and kind == 'text':
                    b.set_raw(e.get('content'))
        elif t == 'message_end':
            m = r.get('message') or {}
            if m.get('role') == 'assistant' and m.get('stopReason') in ('error',):
                msg = m.get('errorMessage') or '模型返回了错误'
                self.add_notice(_friendly_error(msg), 'error', '检查模型设置', ctrl.open_settings)
            elif m.get('role') == 'assistant' and m.get('stopReason') == 'aborted':
                self.add_note('已停止')
        elif t == 'tool_execution_start':
            self._typing(False)
            card = self._add(ToolCard(r.get('toolName', ''), r.get('args')))
            self.tools[r.get('toolCallId')] = card
            self.cur = None
        elif t == 'tool_execution_end':
            card = self.tools.get(r.get('toolCallId'))
            if card is not None:
                res = r.get('result') or {}
                txt = '\n'.join(c.get('text', '') for c in (res.get('content') or []) if isinstance(c, dict))
                card.finish(txt, bool(r.get('isError')), r.get('durationMs'))
            self._typing(True)
        elif t == 'extension_ui_request':
            method = r.get('method')
            rid = r.get('id')
            if method == 'confirm':
                self._typing(False)
                card = ConfirmCard(r.get('title', ''), r.get('message', ''))
                card.decided.connect(lambda ok, rid=rid: (ctrl.respond(rid, confirmed=ok), self._typing(True)))
                card.allowAll.connect(lambda: self.auto_btn.setChecked(True))
                self._add(card)
                self.confirms[rid] = card
                if r.get('timeout'):
                    QTimer.singleShot(int(r['timeout']), card.expire)
                ctrl.attention.emit()
            elif method == 'select':
                card = ChoiceCard(r.get('title', ''), r.get('options') or [])
                card.chosen.connect(lambda o, rid=rid: ctrl.respond(rid, value=o))
                self._add(card)
                ctrl.attention.emit()
            elif method in ('input', 'editor'):
                ctrl.respond(rid, cancelled=True)
            elif method == 'notify':
                self.add_note(str(r.get('message', '')))
        elif t == 'auto_retry_start':
            self.add_note('网络出错，%d 秒后自动重试（第 %d/%d 次）' % (
                int(r.get('delayMs', 0)) // 1000, r.get('attempt', 1), r.get('maxAttempts', 3)))
        elif t == 'auto_retry_end' and not r.get('success'):
            self.add_notice(_friendly_error(r.get('finalError', '重试失败')), 'error', '检查模型设置', ctrl.open_settings)
        elif t == 'agent_settled':
            self._typing(False)
            self.cur = None


ZW = '\u200b'
_LONG = re.compile(r'[^\s\u3000-\u9fff\uff00-\uffef<>]{14,}')
_ENT = re.compile(r'&#?\w+;')


def _soft_token(tok):
    """长串（路径、网址、哈希）里插零宽空格，让它能在 \\ / . _ - 处或每 12 个字符换行。"""
    out, run, i = [], 0, 0
    while i < len(tok):
        m = _ENT.match(tok, i)
        if m:
            out.append(m.group(0))
            i = m.end()
            run += 1
            continue
        ch = tok[i]
        out.append(ch)
        run += 1
        i += 1
        if ch in '\\/._-:=?,;)]}' or run >= 12:
            out.append(ZW)
            run = 0
    return ''.join(out)


def soft_wrap(text):
    """纯文字版：长串可换行，不会把面板撑宽。"""
    return _LONG.sub(lambda m: _soft_token(m.group(0)), text or '')


def _soft_html(html):
    parts = re.split(r'(<[^>]*>)', html)
    for i in range(0, len(parts), 2):
        parts[i] = _LONG.sub(lambda m: _soft_token(m.group(0)), parts[i])
    return ''.join(parts)


def md_html(text):
    doc = QTextDocument()
    doc.setMarkdown(text or '')
    b = doc.begin()
    while b.isValid():
        c = QTextCursor(b)
        f = b.blockFormat()
        f.setLineHeight(135, 1)          # QTextBlockFormat.ProportionalHeight
        if b.textList() is None:
            f.setBottomMargin(7)
        else:
            f.setBottomMargin(3)
        if f.headingLevel():
            f.setTopMargin(4)
        c.setBlockFormat(f)
        lst = b.textList()
        if lst is not None:
            lf = lst.format()
            if lf.indent() != 1:
                lf.setIndent(1)
                lst.setFormat(lf)
        b = b.next()
    doc.setIndentWidth(18)
    html = doc.toHtml()
    body = html.find('<body')
    head, html = (html[:body], html[body:]) if body >= 0 else ('', html)
    html = _soft_html(html).replace('<pre style="', '<pre style="white-space:pre-wrap;')
    # 代码片段加个底色
    return (head + html).replace("font-family:'monospace'", "font-family:'Consolas';background-color:#1b1b1b")


def _friendly_error(msg):
    m = str(msg)
    try:   # 「401: {"message": ...}」这种，取出里面的 message
        j = json.loads(m[m.index('{'):])
        inner = j.get('message') or (j.get('error') or {}).get('message') if isinstance(j, dict) else None
        if inner:
            m = m[:m.index('{')].strip(' :') + ' ' + str(inner)
    except Exception:
        pass
    low = m.lower()
    if '401' in m or 'unauthorized' in low or 'invalid api key' in low or 'authentication' in low:
        return '模型服务拒绝了密钥（401）：API 密钥不对或已过期。\n' + m[:200]
    if '402' in m or 'insufficient' in low or 'balance' in low or 'quota' in low:
        return '模型账户余额不足或额度用完了。\n' + m[:200]
    if '429' in m or 'rate limit' in low:
        return '请求太频繁被限流了，稍等一会儿再试。\n' + m[:200]
    if 'proxy' in low or 'econn' in low or 'timeout' in low or 'connection' in low or 'fetch failed' in low:
        return '连不上模型服务：检查网络；需要代理的服务商要在设置里填代理。\n' + m[:200]
    if 'model' in low and ('not found' in low or 'does not exist' in low):
        return '模型名不对，这个服务商没有这个模型。\n' + m[:200]
    return m[:400]


class _Logo(QWidget):
    def __init__(self, size):
        super().__init__()
        self.setFixedSize(size, size)

    def paintEvent(self, _e):
        p = QPainter(self)
        _paint_logo(p, QRectF(0.5, 0.5, self.width() - 1, self.height() - 1))
        p.end()


class SetupPage(QWidget):
    start = Signal()
    cancel = Signal()

    def __init__(self):
        super().__init__()
        v = QVBoxLayout(self)
        v.setContentsMargins(22, 22, 22, 20)
        v.setSpacing(12)
        v.addWidget(_Logo(52), 0, Qt.AlignLeft)
        v.addWidget(_label('启用维护助手', obj='aH2'))
        v.addWidget(_label('基于开源智能体 pi。它能看懂软件的状态和日志，帮你排查问题、做日常维护。', obj='aHint'))
        card = QFrame()
        card.setObjectName('aCard')
        cl = QVBoxLayout(card)
        cl.setContentsMargins(14, 12, 14, 12)
        cl.setSpacing(10)
        for icon, t, d in (('gauge', '一键体检', '视频库、手机互传、ffmpeg、缓存、磁盘、最近的报错'),
                           ('smartphone', '互传排障', '看传输速度和线路，找出下载慢、连不上的原因'),
                           ('wrench', '日常维护', '重新扫描、清缓存、试转码、改设置（改动前都会问你）')):
            row = QHBoxLayout()
            row.setSpacing(10)
            ic = QLabel()
            ic.setPixmap(svg_pixmap(icon, '#ff7a86', 18, self.devicePixelRatioF()))
            row.addWidget(ic, 0, Qt.AlignTop)
            col = QVBoxLayout()
            col.setSpacing(1)
            a = _label(t)
            a.setStyleSheet('font-weight:600; font-size:13px;')
            b = _label(d, obj='aSub')
            col.addWidget(a)
            col.addWidget(b)
            row.addLayout(col, 1)
            cl.addLayout(row)
        v.addWidget(card)
        self.note = _label('需要下载运行环境（Node.js 约 36 MB + pi 约 40 MB），装在本机数据目录，'
                           '不进安装包、只装一次，装好约占 200 MB。之后需要填一个大模型的 API 密钥（DeepSeek、Kimi 等）。',
                           obj='aSub')
        v.addWidget(self.note)
        v.addStretch(1)
        self.step = _label('', obj='aHint', select=True)
        self.step.hide()
        self.bar = QProgressBar()
        self.bar.setObjectName('aBar')
        self.bar.setTextVisible(False)
        self.bar.setRange(0, 1000)
        self.bar.hide()
        v.addWidget(self.step)
        v.addWidget(self.bar)
        row = QHBoxLayout()
        row.addStretch()
        self.b_cancel = QPushButton('取消')
        self.b_cancel.setObjectName('aGhost')
        self.b_cancel.clicked.connect(self.cancel)
        self.b_cancel.hide()
        self.b_go = QPushButton('  下载并启用')
        self.b_go.setObjectName('aPrimary')
        self.b_go.setIcon(svg_icon('download', '#ffffff', 15))
        self.b_go.setCursor(Qt.PointingHandCursor)
        self.b_go.clicked.connect(self.start)
        row.addWidget(self.b_cancel)
        row.addWidget(self.b_go)
        v.addLayout(row)

    def busy(self, on):
        self.b_go.setEnabled(not on)
        self.b_go.setText('  安装中…' if on else '  下载并启用')
        self.b_cancel.setVisible(on)
        self.bar.setVisible(on)
        self.step.setVisible(True if on else bool(self.step.text()))

    def progress(self, text, frac):
        self.step.setText(text)
        self.step.setStyleSheet('')
        self.step.show()
        if frac < 0:
            self.bar.setRange(0, 0)
        else:
            self.bar.setRange(0, 1000)
            self.bar.setValue(int(frac * 1000))

    def failed(self, msg):
        self.busy(False)
        self.step.setText('安装没成功：%s\n可以再点一次重试；国内网络一般不用代理，公司网络可能要在设置里填代理。' % msg)
        self.step.setStyleSheet('color:#ffb3b3;')
        self.step.show()


class SettingsPage(QWidget):
    saved = Signal()
    back = Signal()
    magpieFound = Signal(dict)

    def __init__(self, ctrl):
        super().__init__()
        self.ctrl = ctrl
        cfg = ctrl.cfg
        outer = QVBoxLayout(self)
        outer.setContentsMargins(0, 0, 0, 0)
        sc = QScrollArea()
        sc.setObjectName('aScroll')
        sc.setWidgetResizable(True)
        sc.setHorizontalScrollBarPolicy(Qt.ScrollBarAlwaysOff)
        body = QWidget()
        body.setObjectName('aScrollBody')
        sc.setWidget(body)
        sc.viewport().setObjectName('aT')
        outer.addWidget(sc)
        v = QVBoxLayout(body)
        v.setContentsMargins(18, 14, 18, 16)
        v.setSpacing(8)
        v.addWidget(_label('模型设置', obj='aH2'))
        v.addWidget(_label('助手要用一个大模型来思考。选服务商、填 API 密钥就行；国内推荐 DeepSeek，便宜好用。', obj='aHint'))
        v.addSpacing(4)

        v.addWidget(_label('服务商', obj='aFieldLab'))
        self.prov = QComboBox()
        self.prov.setObjectName('aField')
        for p in agent.PROVIDERS:
            self.prov.addItem(p[1], p[0])
        v.addWidget(self.prov)

        # Magpie：自动找本机网关、列出模型
        self.mp_box = QFrame()
        self.mp_box.setObjectName('aCard')
        ml = QHBoxLayout(self.mp_box)
        ml.setContentsMargins(10, 8, 8, 8)
        ml.setSpacing(8)
        self.mp_icon = QLabel()
        self.mp_text = _label('', select=True)
        self.mp_text.setStyleSheet('font-size:12px; color:#cfcfcf;')
        self.mp_btn = QPushButton('重新检测')
        self.mp_btn.setObjectName('aSmall')
        self.mp_btn.setCursor(Qt.PointingHandCursor)
        self.mp_btn.clicked.connect(self._detect_magpie)
        ml.addWidget(self.mp_icon, 0, Qt.AlignTop)
        ml.addWidget(self.mp_text, 1)
        ml.addWidget(self.mp_btn, 0, Qt.AlignVCenter)
        v.addWidget(self.mp_box)
        self.mp_box.hide()
        self.magpieFound.connect(self._magpie_result)
        self._mp_busy = False

        v.addWidget(_label('模型', obj='aFieldLab'))
        self.model = QComboBox()
        self.model.setObjectName('aField')
        self.model.setEditable(True)
        v.addWidget(self.model)

        self.url_lab = _label('接口地址（OpenAI 兼容，到 /v1 为止）', obj='aFieldLab')
        self.url = QLineEdit(cfg.get('agent_base_url', ''))
        self.url.setObjectName('aField')
        self.url.setPlaceholderText('例如 https://dashscope.aliyuncs.com/compatible-mode/v1')
        v.addWidget(self.url_lab)
        v.addWidget(self.url)

        kl = QHBoxLayout()
        kl.addWidget(_label('API 密钥', obj='aFieldLab'))
        kl.addStretch()
        self.get_key = QPushButton('去申请密钥 ↗')
        self.get_key.setObjectName('aLink')
        self.get_key.setCursor(Qt.PointingHandCursor)
        self.get_key.clicked.connect(self._open_key_page)
        kl.addWidget(self.get_key)
        v.addLayout(kl)
        kr = QHBoxLayout()
        kr.setSpacing(6)
        self.key = QLineEdit()
        self.key.setObjectName('aField')
        self.key.setEchoMode(QLineEdit.Password)
        self.key.setPlaceholderText('sk-…')
        self.eye = _icon_btn('eye', '显示 / 隐藏', '#a9a9a9', 16)
        self.eye.clicked.connect(lambda: self.key.setEchoMode(
            QLineEdit.Normal if self.key.echoMode() == QLineEdit.Password else QLineEdit.Password))
        kr.addWidget(self.key, 1)
        kr.addWidget(self.eye)
        v.addLayout(kr)
        v.addWidget(_label('密钥用 Windows 数据保护加密后存在本机，只有你的 Windows 账号能解开，不会上传到任何地方。',
                           obj='aSub'))

        v.addSpacing(6)
        v.addWidget(_label('网络代理（可选）', obj='aFieldLab'))
        self.proxy = QLineEdit(cfg.get('agent_proxy', ''))
        self.proxy.setObjectName('aField')
        self.proxy.setPlaceholderText('一般留空；国外服务才需要，如 http://127.0.0.1:7890')
        v.addWidget(self.proxy)

        v.addSpacing(6)
        v.addWidget(_label('助手权限', obj='aFieldLab'))
        self.perm = QComboBox()
        self.perm.setObjectName('aField')
        for pid, name, _desc in agent.PERMS:
            self.perm.addItem(name, pid)
        self.perm.setCurrentIndex(max(0, self.perm.findData(agent.perm_level(cfg))))
        v.addWidget(self.perm)
        self.perm_desc = _label('', obj='aSub')
        v.addWidget(self.perm_desc)
        self.perm.currentIndexChanged.connect(
            lambda _i: self.perm_desc.setText(next(p[2] for p in agent.PERMS if p[0] == self.perm.currentData())))
        self.perm.currentIndexChanged.emit(self.perm.currentIndex())

        v.addSpacing(8)
        self.err = _label('', select=True)
        self.err.setStyleSheet('color:#ffb3b3; font-size:12px;')
        self.err.hide()
        v.addWidget(self.err)
        row = QHBoxLayout()
        self.b_back = QPushButton('返回')
        self.b_back.setObjectName('aGhost')
        self.b_back.clicked.connect(self.back)
        self.b_save = QPushButton('保存并启动')
        self.b_save.setObjectName('aPrimary')
        self.b_save.setCursor(Qt.PointingHandCursor)
        self.b_save.clicked.connect(self._save)
        row.addWidget(self.b_back)
        row.addStretch()
        row.addWidget(self.b_save)
        v.addLayout(row)
        v.addSpacing(10)
        line = QFrame()
        line.setFixedHeight(1)
        line.setStyleSheet('background:#333;')
        v.addWidget(line)
        self.env = _label('', obj='aSub', select=True)
        v.addWidget(self.env)
        er = QHBoxLayout()
        self.b_reinstall = QPushButton('重新安装运行环境')
        self.b_reinstall.setObjectName('aLink')
        self.b_reinstall.setCursor(Qt.PointingHandCursor)
        er.addWidget(self.b_reinstall)
        er.addStretch()
        v.addLayout(er)
        v.addStretch(1)

        self.prov.currentIndexChanged.connect(self._prov_changed)
        pid = cfg.get('agent_provider') or 'deepseek'
        i = max(0, self.prov.findData(pid))
        self.prov.setCurrentIndex(i)
        self._prov_changed(i)
        if cfg.get('agent_model'):
            self.model.setCurrentText(cfg['agent_model'])

    def refresh_env(self):
        n = agent.node_exe()
        ok = agent.installed()
        self.env.setText('运行环境：%s · pi %s · %s' % (
            ('Node.js（%s）' % ('自带' if n and agent.NODE_DIR in n else '系统')) if n else '未安装',
            agent.PI_VERSION, '已安装' if ok else '未安装'))

    def _prov_changed(self, i):
        pid = self.prov.itemData(i)
        p = agent.provider(pid)
        self.model.clear()
        for m in p[3]:
            self.model.addItem(m)
        if pid == self.ctrl.cfg.get('agent_provider') and self.ctrl.cfg.get('agent_model'):
            self.model.setCurrentText(self.ctrl.cfg['agent_model'])
        elif not p[3]:
            self.model.setCurrentText('')
        custom = pid == 'custom'
        magpie = pid == 'magpie'
        self.url_lab.setVisible(custom)
        self.url.setVisible(custom)
        self.get_key.setVisible(bool(p[4]))
        self.get_key.setText('Magpie 说明 ↗' if magpie else '去申请密钥 ↗')
        has = bool(self.ctrl.cfg.get('agent_key_' + pid))
        self.key.clear()
        if has:
            ph = '已保存（不改就留空）'
        elif magpie:
            ph = '留空即可（magpie 设了网关 Key 才要填）'
        else:
            ph = 'sk-…' if pid != 'custom' else '接口的 API 密钥'
        self.key.setPlaceholderText(ph)
        self.model.lineEdit().setPlaceholderText('模型名，例如 qwen-plus' if custom else
                                                 ('供应商/模型，例如 deepseek/deepseek-chat' if magpie else ''))
        self.mp_box.setVisible(magpie)
        if magpie:
            self._detect_magpie()

    def _detect_magpie(self):
        if self._mp_busy:
            return
        self._mp_busy = True
        self.mp_btn.setEnabled(False)
        self.mp_icon.setPixmap(svg_pixmap('refresh-cw', '#a9a9a9', 15, self.devicePixelRatioF()))
        self.mp_text.setText('正在找本机的 magpie 网关…')
        typed = self.key.text().strip()
        pid = 'magpie'
        key = typed or agent.unprotect(self.ctrl.cfg.get('agent_key_' + pid, '')) or 'magpie'

        def work():
            try:
                r = agent.magpie_detect(key)
            except Exception as ex:
                r = {'ok': False, 'error': str(ex), 'models': []}
            self.magpieFound.emit(r)
        threading.Thread(target=work, daemon=True).start()

    def _magpie_result(self, r):
        self._mp_busy = False
        self.mp_btn.setEnabled(True)
        if self.prov.currentData() != 'magpie':
            return
        ok = r.get('ok')
        models = r.get('models') or []
        self.mp_icon.setPixmap(svg_pixmap('check' if ok and not r.get('error') else 'circle-alert',
                                          '#4cc38a' if ok and not r.get('error') else '#f5c451', 15,
                                          self.devicePixelRatioF()))
        if ok:
            t = '已找到 magpie%s（端口 %s），%d 个模型可选' % (
                (' ' + r['version']) if r.get('version') else '', r.get('port'), len(models))
            if r.get('error'):
                t += '\n' + r['error']
        else:
            t = r.get('error') or '没找到 magpie'
        self.mp_text.setText(t)
        if models:
            cur = self.model.currentText().strip() or self.ctrl.cfg.get('agent_model', '')
            self.model.clear()
            self.model.addItems(models)
            if cur:
                self.model.setCurrentText(cur)

    def _open_key_page(self):
        p = agent.provider(self.prov.currentData())
        if p[4]:
            webbrowser.open(p[4])

    def _save(self):
        cfg = self.ctrl.cfg
        pid = self.prov.currentData()
        model = self.model.currentText().strip()
        key = self.key.text().strip()
        if not model:
            return self._error('请填模型名')
        if pid == 'custom' and not self.url.text().strip().startswith('http'):
            return self._error('请填接口地址（http 开头）')
        if not key and not cfg.get('agent_key_' + pid) and pid != 'magpie':
            return self._error('请填 API 密钥')
        cfg['agent_provider'] = pid
        cfg['agent_model'] = model
        if key:
            cfg['agent_key_' + pid] = agent.protect(key)
        cfg['agent_base_url'] = self.url.text().strip()
        cfg['agent_proxy'] = self.proxy.text().strip()
        cfg['agent_perm'] = self.perm.currentData()
        cfg.pop('agent_auto_allow', None)
        self.ctrl.main.save()
        self.key.clear()
        self.err.hide()
        self._prov_changed(self.prov.currentIndex())
        self.saved.emit()

    def _error(self, t):
        self.err.setText(t)
        self.err.show()


# ====================================================================== 面板

class AgentPanel(QWidget):
    closed = Signal()
    moved = Signal()

    SH = 16           # 阴影宽度
    R = 16            # 圆角

    def __init__(self, owner, ctrl):
        super().__init__(owner, Qt.Tool | Qt.FramelessWindowHint | Qt.NoDropShadowWindowHint)
        self.setAttribute(Qt.WA_TranslucentBackground)
        self.ctrl = ctrl
        self.bounds = QRect()
        self._drag = None
        self._pump = _DragPump(self, self.clamp, self.moved.emit)
        self.setMinimumSize(340 + self.SH * 2, 420 + self.SH * 2)
        root = QWidget(self)
        root.setObjectName('agentRoot')
        root.setStyleSheet(PANEL_QSS)
        self.root = root
        lay = QVBoxLayout(self)
        lay.setContentsMargins(self.SH, self.SH - 4, self.SH, self.SH + 4)
        lay.addWidget(root)
        v = QVBoxLayout(root)
        v.setContentsMargins(1, 1, 1, 1)
        v.setSpacing(0)

        # 顶栏（按住可拖动面板）
        self.header = QFrame()
        self.header.setObjectName('aHeader')
        self.header.setFixedHeight(56)
        self.header.setCursor(Qt.SizeAllCursor)
        hl = QHBoxLayout(self.header)
        hl.setContentsMargins(14, 0, 10, 0)
        hl.setSpacing(10)
        hl.addWidget(_Logo(30))
        col = QVBoxLayout()
        col.setSpacing(1)
        col.setContentsMargins(0, 0, 0, 0)
        self.title = _label('维护助手', obj='aTitle', wrap=False)
        sub = QHBoxLayout()
        sub.setSpacing(5)
        self.dot = QLabel()
        self.dot.setFixedSize(7, 7)
        self.sub = _label('', obj='aSub', wrap=False)
        sub.addWidget(self.dot)
        sub.addWidget(self.sub, 1)
        col.addStretch()
        col.addWidget(self.title)
        col.addLayout(sub)
        col.addStretch()
        hl.addLayout(col, 1)
        self.b_new = _icon_btn('square-pen', '新对话')
        self.b_set = _icon_btn('settings', '模型设置')
        self.b_close = _icon_btn('x', '关闭面板（按钮还在）', '#d0d0d0', 18, 'aIconBtn')
        self.b_close.setObjectName('aIconBtn')
        self.b_close.setProperty('class', 'close')
        self.b_close.setStyleSheet('QPushButton:hover { background:rgba(255,70,85,0.20); }')
        for b in (self.b_new, self.b_set, self.b_close):
            hl.addWidget(b)
        v.addWidget(self.header)

        self.stack = QStackedWidget()
        self.stack.setObjectName('aStack')
        self.chat = ChatPage()
        self.setup = SetupPage()
        self.settings = SettingsPage(ctrl)
        for w in (self.chat, self.setup, self.settings):
            self.stack.addWidget(w)
        v.addWidget(self.stack, 1)

        self.b_close.clicked.connect(self.hide_animated)
        self.b_new.clicked.connect(self._new_chat)
        self.chat.set_auto(agent.perm_level(ctrl.cfg) == 'full')
        self.chat.autoChanged.connect(self._auto_changed)
        self.b_set.clicked.connect(self.open_settings)
        self.settings.back.connect(self._settings_back)
        self.settings.saved.connect(self._settings_saved)
        self.settings.b_reinstall.clicked.connect(self._reinstall)
        self.setup.start.connect(self._install)
        self.setup.cancel.connect(ctrl.cancel_install)
        self.chat.send.connect(self._send)
        self.chat.stop.connect(ctrl.abort)
        ctrl.stateChanged.connect(self._state)
        ctrl.record.connect(lambda r: self.chat.handle(r, ctrl))
        ctrl.installStep.connect(self.setup.progress)
        ctrl.installDone.connect(self._installed)
        ctrl.exited.connect(self._exited)
        ctrl.open_settings = self.open_settings

        self._fade = QPropertyAnimation(self, b'windowOpacity', self)
        self._fade.setDuration(150)
        self._fade.setEasingCurve(QEasingCurve.OutCubic)
        self._fade.finished.connect(self._fade_done)
        self._hiding = False
        self._state(ctrl.state, ctrl.detail)

    # ---- 外观
    def paintEvent(self, _e):
        p = QPainter(self)
        p.setRenderHint(QPainter.Antialiasing)
        r = QRectF(self.rect()).adjusted(self.SH, self.SH - 4, -self.SH, -self.SH - 4)
        for i in range(self.SH, 0, -2):
            a = int(34 * (1 - i / self.SH) ** 2) + 2
            path = QPainterPath()
            path.addRoundedRect(r.adjusted(-i, -i + 4, i, i + 4), self.R + i, self.R + i)
            p.fillPath(path, QColor(0, 0, 0, a))
        path = QPainterPath()
        path.addRoundedRect(r, self.R, self.R)
        g = QLinearGradient(r.topLeft(), r.bottomLeft())
        g.setColorAt(0, QColor('#262626'))
        g.setColorAt(1, QColor('#202020'))
        p.fillPath(path, g)
        p.setPen(QPen(QColor(255, 255, 255, 22), 1))
        p.drawPath(path)
        # 顶部一条品牌色细光
        top = QPainterPath()
        top.addRoundedRect(QRectF(r.left() + self.R, r.top(), r.width() - self.R * 2, 2), 1, 1)
        gg = QLinearGradient(r.left(), 0, r.right(), 0)
        gg.setColorAt(0, QColor(255, 70, 85, 0))
        gg.setColorAt(0.5, QColor(255, 70, 85, 160))
        gg.setColorAt(1, QColor(255, 70, 85, 0))
        p.fillPath(top, gg)
        p.end()

    def _state(self, state, detail):
        color = {'ready': '#4cc38a', 'busy': '#f5c451', 'starting': '#f5c451', 'installing': '#f5c451',
                 'error': '#ff6b6b'}.get(state, '#6a6a6a')
        self.dot.setStyleSheet('background:%s; border-radius:3px;' % color)
        if state == 'installing':
            text = '正在安装…'
        elif state == 'busy':
            text = detail or '正在思考…'
        elif state == 'starting':
            text = '正在启动…'
        elif state == 'error':
            text = detail or '出错了'
        elif not self.ctrl.installed():
            text = '未启用'
        elif not self.ctrl.configured():
            text = '还没设置模型'
        else:
            text = self.ctrl.model_label()
        self.sub.setText(text)
        self.chat.set_running(state == 'busy')

    # ---- 页面切换
    def choose_page(self):
        self._state(self.ctrl.state, self.ctrl.detail)
        if self.ctrl.state == 'installing' or not self.ctrl.installed():
            self.stack.setCurrentWidget(self.setup)
            self.b_new.hide()
        elif not self.ctrl.configured():
            self.open_settings()
        else:
            self.stack.setCurrentWidget(self.chat)
            self.b_new.show()
            self.ctrl.ensure_started()
            QTimer.singleShot(0, self.chat.input.setFocus)

    def open_settings(self):
        self.settings.refresh_env()
        self.settings.b_back.setVisible(self.ctrl.configured() and self.ctrl.installed())
        self.stack.setCurrentWidget(self.settings)
        self.b_new.hide()

    def _settings_back(self):
        self.choose_page()

    def _auto_changed(self, on):
        """「不用问我」= 完全访问；关掉回到之前的档位。即时生效（扩展每次都向软件问当前权限），不用重启助手。"""
        cfg = self.ctrl.cfg
        cur = agent.perm_level(cfg)
        if on:
            if cur != 'full':
                cfg['agent_perm_prev'] = cur
            cfg['agent_perm'] = 'full'
        else:
            prev = cfg.get('agent_perm_prev')
            cfg['agent_perm'] = prev if prev in ('ask', 'managed') else 'managed'
        self.ctrl.main.save()
        i = self.settings.perm.findData(cfg['agent_perm'])
        if i >= 0:
            self.settings.perm.setCurrentIndex(i)
        applog.log.info('维护助手：「不用问我」%s', '打开' if on else '关闭')

    def _settings_saved(self):
        self.chat.set_auto(agent.perm_level(self.ctrl.cfg) == 'full')
        self.ctrl.restart()
        self.stack.setCurrentWidget(self.chat)
        self.b_new.show()
        self._state(self.ctrl.state, self.ctrl.detail)

    def _install(self):
        self.setup.busy(True)
        self.ctrl.install()

    def _reinstall(self):
        self.ctrl.shutdown()
        agent.uninstall()
        self.setup.busy(False)
        self.stack.setCurrentWidget(self.setup)
        self._state('idle', '')

    def _installed(self, ok, msg):
        if ok:
            self.setup.busy(False)
            self.ctrl._set('idle', '')
            self.choose_page()
        else:
            self.ctrl._set('idle', '')
            self.setup.failed(msg)

    def _exited(self, code, err):
        if err:
            tail = err.strip().splitlines()[-4:]
            self.chat.add_notice('助手进程退出了（代码 %s）。\n%s' % (code, '\n'.join(tail)[-400:]), 'error',
                                 '重新启动', self.ctrl.restart)

    def _send(self, text):
        if not self.ctrl.configured():
            self.open_settings()
            return
        self.chat.add_user(text)
        if not self.ctrl.prompt(text):
            self.chat.add_notice(self.ctrl.detail or '助手没能启动', 'error', '模型设置', self.open_settings)

    def _new_chat(self):
        self.ctrl.new_chat()
        self.chat.clear()

    # ---- 拖动顶栏
    def mousePressEvent(self, e):
        if e.button() == Qt.LeftButton and self.header.geometry().translated(self.root.pos()).contains(e.position().toPoint()):
            self._drag = True
            self._pump.begin(e.globalPosition().toPoint(), self.pos())

    def mouseReleaseEvent(self, e):
        if self._drag:
            self._pump.end()
        self._drag = None

    def clamp(self, pos):
        b = self.bounds
        if b.isNull():
            return pos
        x = max(b.left() - self.SH, min(pos.x(), b.right() - self.width() + self.SH))
        y = max(b.top() - self.SH + 4, min(pos.y(), b.bottom() - self.height() + self.SH + 4))
        return QPoint(x, y)

    def keyPressEvent(self, e):
        if e.key() == Qt.Key_Escape:
            self.hide_animated()
            return
        super().keyPressEvent(e)

    # ---- 显示 / 隐藏动画
    def show_animated(self):
        self._hiding = False
        self.setWindowOpacity(0.0)
        self.show()
        self.raise_()
        self.activateWindow()
        self._fade.stop()
        self._fade.setStartValue(0.0)
        self._fade.setEndValue(1.0)
        self._fade.start()

    def hide_animated(self):
        if not self.isVisible():
            return
        self._hiding = True
        self._fade.stop()
        self._fade.setStartValue(self.windowOpacity())
        self._fade.setEndValue(0.0)
        self._fade.start()

    def _fade_done(self):
        if self._hiding:
            self.hide()
            self.setWindowOpacity(1.0)
            self._hiding = False
            self.closed.emit()


# ====================================================================== 把按钮、面板挂到主窗口上

class AgentDock(QObject):
    def __init__(self, main):
        super().__init__(main)
        self.main = main
        cfg = main.cfg
        cfg.setdefault('agent_fab', True)
        self.ctrl = AgentController(main)
        self.fab = FloatingButton(main)
        self.panel = AgentPanel(main, self.ctrl)
        self.ctrl.attention.connect(self._attention)
        self.fab.clicked.connect(self.toggle)
        self.fab.moved.connect(self._fab_moved)
        self.panel.moved.connect(self._panel_moved)
        self.ctrl.stateChanged.connect(lambda s, d: self.fab.set_state(s))
        self._fab_rel = None     # 相对主窗口内容区的位置
        self._panel_rel = None
        self._suppressed = False
        main.installEventFilter(self)
        QTimer.singleShot(0, self.sync)

    def bounds(self):
        m = self.main
        cw = m.centralWidget()
        r = QRect(cw.mapToGlobal(QPoint(0, 0)), cw.size()) if cw else m.geometry()
        tb = getattr(m, 'title_bar', None)
        if tb is not None and tb.isVisible():
            top = tb.mapToGlobal(QPoint(0, tb.height())).y()
            r.setTop(max(r.top(), top))
        return r.adjusted(6, 6, -6, -6)

    def _visible_ok(self):
        m = self.main
        return (m.isVisible() and not m.isMinimized() and not self._suppressed and bool(m.cfg.get('agent_fab', True)))

    def sync(self):
        b = self.bounds()
        self.fab.bounds = b
        self.panel.bounds = b
        if self._fab_rel is None:
            fx, fy = (self.main.cfg.get('agent_fab_pos') or [None, None])[:2]
            if fx is None:
                # 默认放在视频列表区的右下角，不挡右边播放器的控制条
                c = getattr(self.main, 'center', None)
                if c is not None and c.isVisible() and c.width() > 200:
                    br = c.mapToGlobal(QPoint(c.width(), c.height()))
                    self._fab_rel = QPoint(br.x() - b.left() - self.fab.VIS - 34, br.y() - b.top() - self.fab.VIS - 22)
                else:
                    self._fab_rel = QPoint(b.width() - self.fab.VIS - 22, b.height() - self.fab.VIS - 22)
            else:
                self._fab_rel = QPoint(int(fx * b.width()), int(fy * b.height()))
        self.fab.move(self.fab.clamp(b.topLeft() + self._fab_rel - QPoint(self.fab.PAD, self.fab.PAD)))
        if self.panel.isVisible() and self._panel_rel is not None:
            self._fit_panel()
            self.panel.move(self.panel.clamp(b.topLeft() + self._panel_rel))
        ok = self._visible_ok()
        if ok and not self.fab.isVisible():
            self.fab.show()
        elif not ok and self.fab.isVisible():
            self.fab.hide()
        if not ok and self.panel.isVisible():
            self.panel.hide()
            self._panel_was_open = True
        elif ok and getattr(self, '_panel_was_open', False):
            self._panel_was_open = False
            self.panel.show()
        if ok:
            self.fab.raise_()

    def _fab_moved(self):
        b = self.bounds()
        self._fab_rel = self.fab.pos() + QPoint(self.fab.PAD, self.fab.PAD) - b.topLeft()
        self.main.cfg['agent_fab_pos'] = [round(self._fab_rel.x() / max(1, b.width()), 4),
                                          round(self._fab_rel.y() / max(1, b.height()), 4)]

    def _panel_moved(self):
        self._panel_rel = self.panel.pos() - self.bounds().topLeft()

    def _fit_panel(self):
        b = self.bounds()
        w = min(420, b.width() - 8) + self.panel.SH * 2
        h = min(660, b.height() - 8) + self.panel.SH * 2
        self.panel.resize(max(self.panel.minimumWidth(), w), max(self.panel.minimumHeight(), h))

    def toggle(self):
        if self.panel.isVisible() and not self.panel._hiding:
            self.panel.hide_animated()
        else:
            self.open()

    def open(self):
        self._fit_panel()
        pos = self._place()
        self.panel.move(pos)
        self._panel_rel = pos - self.bounds().topLeft()
        self.panel.choose_page()
        self.panel.show_animated()
        self.fab.raise_()

    def _place(self):
        """面板贴着按钮打开：优先上下方，放不下就放左右侧；都放不下再夹到窗口内。尽量不盖住按钮。"""
        b = self.bounds()
        P = self.panel
        pw, ph = P.width() - P.SH * 2, P.height() - P.SH * 2
        fr = self.fab.geometry().adjusted(self.fab.PAD, self.fab.PAD, -self.fab.PAD, -self.fab.PAD)
        gap = 10
        right_half = fr.center().x() > b.center().x()
        low_half = fr.center().y() > b.center().y()
        ax = fr.right() - pw if right_half else fr.left()
        ay = max(b.top(), min(fr.center().y() - ph // 2, b.bottom() - ph))
        above = (ax, fr.top() - gap - ph)
        below = (ax, fr.bottom() + gap)
        left = (fr.left() - gap - pw, ay)
        right = (fr.right() + gap, ay)
        order = ([above, below] if low_half else [below, above]) + ([left, right] if right_half else [right, left])
        for x, y in order:
            r = QRect(int(x), int(y), pw, ph)
            if b.contains(r):
                return P.clamp(QPoint(r.x() - P.SH, r.y() - P.SH + 4))
        x, y = order[2]
        return P.clamp(QPoint(int(x) - P.SH, int(y) - P.SH + 4))

    def _attention(self):
        if not self.panel.isVisible() and self._visible_ok():
            self.open()

    def suppress(self, on):
        """全屏播放时把按钮和面板藏起来。"""
        self._suppressed = on
        self.sync()

    def set_enabled(self, on):
        self.main.cfg['agent_fab'] = bool(on)
        if not on:
            self.panel.hide()
        self.sync()

    def shutdown(self):
        self.ctrl.shutdown()

    def eventFilter(self, o, e):
        if o is self.main and e.type() in (QEvent.Move, QEvent.Resize, QEvent.Show, QEvent.Hide,
                                           QEvent.WindowStateChange):
            QTimer.singleShot(0, self.sync)
        return False

