# -*- coding: utf-8 -*-
"""沉浸式标题栏：主窗口去掉系统标题栏，自己画一条和下面左栏 / 内容区同色的标题栏。

- 拖动、双击最大化、边缘拉伸都交给系统（startSystemMove / startSystemResize），Aero 吸附照常可用。
- Windows 上补回 WS_MINIMIZEBOX / WS_MAXIMIZEBOX / WS_SYSMENU，点任务栏图标能最小化，Alt+空格菜单可用。
- 设置里可以切回系统标题栏（config: native_titlebar），这时只把系统标题栏染成深色（Win11）。
"""
import sys

from PySide6.QtCore import QEvent, QObject, QPointF, QRect, QRectF, Qt
from PySide6.QtGui import QColor, QFont, QIcon, QPainter, QPen, QPixmap
from PySide6.QtWidgets import QApplication, QHBoxLayout, QLabel, QPushButton, QWidget

BAR_H = 40
EDGE = 6


def app_icon():
    """红底白 V 的应用图标（窗口、任务栏用）。"""
    ic = QIcon()
    for s in (16, 20, 24, 32, 40, 48, 64, 128, 256):
        pm = QPixmap(s, s)
        pm.fill(Qt.transparent)
        p = QPainter(pm)
        p.setRenderHint(QPainter.Antialiasing)
        p.setPen(Qt.NoPen)
        p.setBrush(QColor('#c42b3c'))
        p.drawRoundedRect(QRectF(0, 0, s, s), s * 0.22, s * 0.22)
        f = QFont('Segoe UI')
        f.setBold(True)
        f.setPixelSize(max(8, int(s * 0.62)))
        p.setFont(f)
        p.setPen(QColor('#ffffff'))
        p.drawText(QRect(0, 0, s, s), Qt.AlignCenter, 'V')
        p.end()
        ic.addPixmap(pm)
    return ic


class _CapBtn(QPushButton):
    """最小化 / 最大化 / 关闭，线条自己画，跟 Win11 一样 46 宽。"""

    def __init__(self, kind, parent=None):
        super().__init__(parent)
        self.kind = kind
        self.setFixedSize(46, BAR_H)
        self.setFocusPolicy(Qt.NoFocus)
        self.setFlat(True)
        self.setObjectName('capBtn')
        self.maxed = False
        self._hover = False
        tips = {'min': '最小化', 'max': '最大化', 'close': '关闭'}
        self.setToolTip(tips[kind])

    def enterEvent(self, e):
        self._hover = True
        self.update()

    def leaveEvent(self, e):
        self._hover = False
        self.update()

    def paintEvent(self, e):
        p = QPainter(self)
        p.setRenderHint(QPainter.Antialiasing)
        down = self.isDown()
        if self._hover or down:
            if self.kind == 'close':
                p.fillRect(self.rect(), QColor('#c42b3c') if not down else QColor('#a52433'))
            else:
                p.fillRect(self.rect(), QColor(255, 255, 255, 26 if not down else 16))
        col = QColor('#ffffff') if (self._hover and self.kind == 'close') else QColor('#e0e0e0')
        p.setPen(QPen(col, 1))
        cx, cy = self.width() / 2, self.height() / 2
        if self.kind == 'min':
            p.drawLine(QPointF(cx - 5, cy + 0.5), QPointF(cx + 5, cy + 0.5))
        elif self.kind == 'max':
            if self.maxed:
                p.drawRoundedRect(QRectF(cx - 5.5, cy - 3.5, 8, 8), 1.5, 1.5)
                p.drawLine(QPointF(cx - 3.5, cy - 5.5), QPointF(cx + 3.5, cy - 5.5))
                p.drawLine(QPointF(cx + 5.5, cy - 3.5), QPointF(cx + 5.5, cy + 3.5))
                p.drawArc(QRectF(cx + 1.5, cy - 5.5, 4, 4), 0, 90 * 16)
            else:
                p.drawRoundedRect(QRectF(cx - 5, cy - 5, 10, 10), 1.5, 1.5)
        else:
            p.drawLine(QPointF(cx - 5, cy - 5), QPointF(cx + 5, cy + 5))
            p.drawLine(QPointF(cx + 5, cy - 5), QPointF(cx - 5, cy + 5))
        p.end()


class TitleBar(QWidget):
    """标题栏底色分段：左栏宽度那段 #202020，其余 #272727，看起来是下面两栏一直延伸到顶。"""

    def __init__(self, win, title, side_w):
        super().__init__(win)
        self.win = win
        self.side_w = side_w
        self.setFixedHeight(BAR_H)
        self.setAttribute(Qt.WA_StyledBackground, False)
        lay = QHBoxLayout(self)
        lay.setContentsMargins(14, 0, 0, 0)
        lay.setSpacing(10)
        self.mark = QLabel()
        self.mark.setFixedSize(28, 28)
        self.mark.setPixmap(app_icon().pixmap(28, 28))
        self.mark.setStyleSheet('background:transparent;')
        self.name = QLabel(title)
        self.name.setObjectName('appName')
        lay.addWidget(self.mark)
        lay.addWidget(self.name)
        lay.addStretch(1)
        self.b_min = _CapBtn('min', self)
        self.b_max = _CapBtn('max', self)
        self.b_close = _CapBtn('close', self)
        self.b_min.clicked.connect(win.showMinimized)
        self.b_max.clicked.connect(self.toggle_max)
        self.b_close.clicked.connect(win.close)
        for b in (self.b_min, self.b_max, self.b_close):
            lay.addWidget(b)

    def toggle_max(self):
        if self.win.isMaximized():
            self.win.showNormal()
        else:
            self.win.showMaximized()

    def sync_state(self):
        m = self.win.isMaximized()
        self.b_max.maxed = m
        self.b_max.setToolTip('向下还原' if m else '最大化')
        self.b_max.update()

    def paintEvent(self, e):
        p = QPainter(self)
        p.fillRect(QRect(0, 0, self.side_w, self.height()), QColor('#202020'))
        p.fillRect(QRect(self.side_w, 0, self.width() - self.side_w, self.height()), QColor('#272727'))
        p.setPen(QColor('#333333'))
        p.drawLine(self.side_w - 1, 0, self.side_w - 1, self.height())
        p.end()

    def _on_controls(self, pos):
        w = self.childAt(pos)
        return isinstance(w, _CapBtn)

    def mousePressEvent(self, e):
        if e.button() == Qt.LeftButton and not self._on_controls(e.position().toPoint()):
            h = self.win.windowHandle()
            if h is not None:
                h.startSystemMove()
                e.accept()
                return
        super().mousePressEvent(e)

    def mouseDoubleClickEvent(self, e):
        if e.button() == Qt.LeftButton and not self._on_controls(e.position().toPoint()):
            self.toggle_max()
            e.accept()
            return
        super().mouseDoubleClickEvent(e)


class EdgeResizer(QObject):
    """无边框窗口的边缘拉伸：鼠标在窗口边 6px 内时换光标，按下交给系统拉伸。"""

    def __init__(self, win):
        super().__init__(win)
        self.win = win
        self._cur = None
        QApplication.instance().installEventFilter(self)

    def _edges(self, gp):
        w = self.win
        if w.isMaximized() or w.isFullScreen() or not w.isVisible():
            return Qt.Edges()
        g = w.frameGeometry()
        if not g.adjusted(-1, -1, 1, 1).contains(gp):
            return Qt.Edges()
        x, y = gp.x() - g.x(), gp.y() - g.y()
        ed = Qt.Edges()
        if x < EDGE:
            ed |= Qt.LeftEdge
        elif x >= g.width() - EDGE:
            ed |= Qt.RightEdge
        if y < EDGE:
            ed |= Qt.TopEdge
        elif y >= g.height() - EDGE:
            ed |= Qt.BottomEdge
        return ed

    @staticmethod
    def _cursor(ed):
        L, R, T, B = Qt.LeftEdge, Qt.RightEdge, Qt.TopEdge, Qt.BottomEdge
        if ed in (L | T, R | B):
            return Qt.SizeFDiagCursor
        if ed in (R | T, L | B):
            return Qt.SizeBDiagCursor
        if ed & (L | R):
            return Qt.SizeHorCursor
        if ed & (T | B):
            return Qt.SizeVerCursor
        return None

    def eventFilter(self, obj, ev):
        t = ev.type()
        if t not in (QEvent.MouseMove, QEvent.MouseButtonPress, QEvent.HoverMove):
            return False
        if not isinstance(obj, QWidget) or obj.window() is not self.win:
            return False
        try:
            gp = ev.globalPosition().toPoint()
        except AttributeError:
            return False
        ed = self._edges(gp)
        cur = self._cursor(ed) if ed else None
        if cur != self._cur:
            if self._cur is not None:
                QApplication.restoreOverrideCursor()
            if cur is not None:
                QApplication.setOverrideCursor(cur)
            self._cur = cur
        if t == QEvent.MouseButtonPress and ed and ev.button() == Qt.LeftButton:
            h = self.win.windowHandle()
            if h is not None and h.startSystemResize(ed):
                return True
        return False

    def reset(self):
        if self._cur is not None:
            QApplication.restoreOverrideCursor()
            self._cur = None


def win_fix_styles(win):
    """无边框窗口补回最小化/最大化/系统菜单样式位（任务栏点击最小化、Win+↓ 等）。"""
    if not sys.platform.startswith('win'):
        return
    try:
        import ctypes
        hwnd = int(win.winId())
        GWL_STYLE = -16
        WS_SYSMENU, WS_MINIMIZEBOX, WS_MAXIMIZEBOX = 0x00080000, 0x00020000, 0x00010000
        u = ctypes.windll.user32
        get = getattr(u, 'GetWindowLongPtrW', u.GetWindowLongW)
        setf = getattr(u, 'SetWindowLongPtrW', u.SetWindowLongW)
        st = get(hwnd, GWL_STYLE)
        setf(hwnd, GWL_STYLE, st | WS_SYSMENU | WS_MINIMIZEBOX | WS_MAXIMIZEBOX)
    except Exception:
        pass


def win_dark_caption(win, color=0x00202020):
    """系统标题栏模式：打开深色标题栏（Win10 1809+），Win11 再把标题栏染成 #202020。"""
    if not sys.platform.startswith('win'):
        return
    try:
        import ctypes
        from ctypes import wintypes
        hwnd = wintypes.HWND(int(win.winId()))
        dwm = ctypes.windll.dwmapi
        on = ctypes.c_int(1)
        for attr in (20, 19):   # DWMWA_USE_IMMERSIVE_DARK_MODE（新/旧编号）
            if dwm.DwmSetWindowAttribute(hwnd, attr, ctypes.byref(on), ctypes.sizeof(on)) == 0:
                break
        c = ctypes.c_uint(color)   # COLORREF 0x00BBGGRR，灰色三个分量一样
        dwm.DwmSetWindowAttribute(hwnd, 35, ctypes.byref(c), ctypes.sizeof(c))   # DWMWA_CAPTION_COLOR
        tc = ctypes.c_uint(0x00F2F2F2)
        dwm.DwmSetWindowAttribute(hwnd, 36, ctypes.byref(tc), ctypes.sizeof(tc))  # DWMWA_TEXT_COLOR
    except Exception:
        pass
