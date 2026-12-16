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


# ------------------------------------------------------------------ Win11 圆角 + 阴影
# 只靠 Qt.FramelessWindowHint 的窗口是 WS_POPUP，Win11 不给它圆角和阴影（看起来像 Win10 的方框）。
# 做法：补回 WS_CAPTION | WS_THICKFRAME，让 DWM 把它当普通窗口（圆角、阴影、吸附、最大化动画都有），
# 再在 WM_NCCALCSIZE 里把非客户区去掉，WM_NCHITTEST 里自己告诉系统哪里是边、哪里是标题栏。
WM_NCCALCSIZE = 0x0083
WM_NCHITTEST = 0x0084
HTCLIENT, HTCAPTION = 1, 2
HTLEFT, HTRIGHT, HTTOP, HTTOPLEFT, HTTOPRIGHT, HTBOTTOM, HTBOTTOMLEFT, HTBOTTOMRIGHT = 10, 11, 12, 13, 14, 15, 16, 17


def win_native_frame(win):
    """在窗口创建后调用一次。成功返回 True（之后 nativeEvent 交给 win_native_event 处理）。"""
    if not sys.platform.startswith('win'):
        return False
    try:
        import ctypes
        from ctypes import wintypes
        hwnd = int(win.winId())
        u = ctypes.windll.user32
        get = getattr(u, 'GetWindowLongPtrW', u.GetWindowLongW)
        setf = getattr(u, 'SetWindowLongPtrW', u.SetWindowLongW)
        WS_CAPTION, WS_THICKFRAME = 0x00C00000, 0x00040000
        WS_SYSMENU, WS_MINIMIZEBOX, WS_MAXIMIZEBOX = 0x00080000, 0x00020000, 0x00010000
        st = get(hwnd, -16)
        setf(hwnd, -16, st | WS_CAPTION | WS_THICKFRAME | WS_SYSMENU | WS_MINIMIZEBOX | WS_MAXIMIZEBOX)
        dwm = ctypes.windll.dwmapi
        h = wintypes.HWND(hwnd)

        class MARGINS(ctypes.Structure):
            _fields_ = [('l', ctypes.c_int), ('r', ctypes.c_int), ('t', ctypes.c_int), ('b', ctypes.c_int)]
        # 把 DWM 边框延伸 1px 进客户区：Win10 上也能有阴影
        dwm.DwmExtendFrameIntoClientArea(h, ctypes.byref(MARGINS(0, 0, 1, 0)))
        on = ctypes.c_int(1)
        for attr in (20, 19):   # 深色模式（影响系统画的边框/菜单）
            if dwm.DwmSetWindowAttribute(h, attr, ctypes.byref(on), ctypes.sizeof(on)) == 0:
                break
        rnd = ctypes.c_int(2)   # DWMWA_WINDOW_CORNER_PREFERENCE = DWMWCP_ROUND（Win11）
        dwm.DwmSetWindowAttribute(h, 33, ctypes.byref(rnd), ctypes.sizeof(rnd))
        border = ctypes.c_uint(0x00383838)   # DWMWA_BORDER_COLOR（Win11），细边和卡片边框同色
        dwm.DwmSetWindowAttribute(h, 34, ctypes.byref(border), ctypes.sizeof(border))
        SWP = 0x0001 | 0x0002 | 0x0004 | 0x0010 | 0x0020   # NOSIZE|NOMOVE|NOZORDER|NOACTIVATE|FRAMECHANGED
        u.SetWindowPos(hwnd, 0, 0, 0, 0, 0, SWP)
        return True
    except Exception:
        return False


def win_native_event(win, message):
    """返回 (handled, result)。"""
    import ctypes
    from ctypes import wintypes
    msg = wintypes.MSG.from_address(int(message))
    if msg.message == WM_NCCALCSIZE:
        if not msg.wParam:
            return False, 0
        u = ctypes.windll.user32
        if u.IsZoomed(msg.hWnd):
            # 最大化时窗口会超出屏幕一圈边框厚度，把客户区收回到屏幕内
            rc = wintypes.RECT.from_address(msg.lParam)
            try:
                dpi = u.GetDpiForWindow(msg.hWnd)
                fx = u.GetSystemMetricsForDpi(32, dpi) + u.GetSystemMetricsForDpi(92, dpi)
                fy = u.GetSystemMetricsForDpi(33, dpi) + u.GetSystemMetricsForDpi(92, dpi)
            except Exception:
                fx = u.GetSystemMetrics(32) + u.GetSystemMetrics(92)
                fy = u.GetSystemMetrics(33) + u.GetSystemMetrics(92)
            rc.left += fx
            rc.right -= fx
            rc.top += fy
            rc.bottom -= fy
        return True, 0
    if msg.message == WM_NCHITTEST:
        u = ctypes.windll.user32
        x = ctypes.c_short(msg.lParam & 0xFFFF).value
        y = ctypes.c_short((msg.lParam >> 16) & 0xFFFF).value
        rc = wintypes.RECT()
        u.GetWindowRect(msg.hWnd, ctypes.byref(rc))
        dpr = win.devicePixelRatioF() or 1.0
        e = int(EDGE * dpr)
        zoomed = bool(u.IsZoomed(msg.hWnd))
        if not zoomed:
            left, right = x < rc.left + e, x >= rc.right - e
            top, bottom = y < rc.top + e, y >= rc.bottom - e
            if top and left:
                return True, HTTOPLEFT
            if top and right:
                return True, HTTOPRIGHT
            if bottom and left:
                return True, HTBOTTOMLEFT
            if bottom and right:
                return True, HTBOTTOMRIGHT
            if left:
                return True, HTLEFT
            if right:
                return True, HTRIGHT
            if top:
                return True, HTTOP
            if bottom:
                return True, HTBOTTOM
        tb = getattr(win, 'title_bar', None)
        if tb is not None and tb.isVisible():
            # 标题栏空白处交给系统：拖动、双击最大化、拖到屏幕顶/边吸附、右键系统菜单
            top_y = rc.top + (int(round(win.contentsMargins().top() * dpr)) if not zoomed else 0)
            if zoomed:
                try:
                    dpi = u.GetDpiForWindow(msg.hWnd)
                    top_y += u.GetSystemMetricsForDpi(33, dpi) + u.GetSystemMetricsForDpi(92, dpi)
                except Exception:
                    pass
            if top_y <= y < top_y + int(BAR_H * dpr):
                btn_left = rc.right - int((46 * 3 + 2) * dpr)
                if x < btn_left:
                    return True, HTCAPTION
        return True, HTCLIENT
    return False, 0
