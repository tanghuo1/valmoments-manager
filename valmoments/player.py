# -*- coding: utf-8 -*-
"""内置播放器。

全屏不再用 QVideoWidget.setFullScreen（在 Windows 上会把画面拆成独立窗口、退出后回不来），
而是让主窗口进入全屏、把其他面板藏起来，画面始终留在原来的框里。

操作（参考 PotPlayer / YouTube / mpv 的常用习惯）：
  单击画面 播放/暂停    双击画面 全屏    滚轮 音量
  空格 播放/暂停   ← → 快退/快进 5 秒（Shift 1 秒）   J / L 快退/快进 10 秒
  ↑ ↓ 音量   M 静音   , . 逐帧   [ ] 减速/加速   \\ 恢复 1 倍速
  F / Enter 全屏   Esc 退出全屏   PageUp / PageDown 上一个/下一个视频
  0~9 跳到 0%~90%   S 截图   R 单个循环
"""
import os
import time

from PySide6.QtCore import QEvent, QObject, QPoint, QPointF, QRectF, QStandardPaths, Qt, QTimer, QUrl, Signal
from PySide6.QtGui import QColor, QCursor, QIcon, QPainter, QPainterPath, QPen, QPixmap, QPolygonF, QWindow
from PySide6.QtMultimedia import QAudioOutput, QMediaPlayer
from PySide6.QtMultimediaWidgets import QVideoWidget
from PySide6.QtWidgets import (QAbstractItemView, QAbstractSpinBox, QApplication, QComboBox, QHBoxLayout,
                               QLabel, QLineEdit, QMenu, QPushButton, QSizePolicy, QSlider, QStackedWidget,
                               QStyle, QStyleOptionSlider, QTextEdit, QPlainTextEdit, QToolTip, QVBoxLayout,
                               QWidget)

try:
    from .flow import FlowBox
except ImportError:
    from valmoments.flow import FlowBox

FRAME_MS = 17  # 约 60fps 一帧
SPEEDS = [0.25, 0.5, 0.75, 1.0, 1.25, 1.5, 2.0, 3.0]


def _fmt(ms):
    s = max(0, int(ms // 1000))
    if s >= 3600:
        return '%d:%02d:%02d' % (s // 3600, s % 3600 // 60, s % 60)
    return '%d:%02d' % (s // 60, s % 60)


def shot_dir():
    base = QStandardPaths.writableLocation(QStandardPaths.PicturesLocation) or os.path.expanduser('~')
    return os.path.join(base, '无畏契约精彩瞬间截图')


# ------------------------------------------------------------------ 图标（自己画，不依赖图片文件）
def icon(kind, color='#f2f2f2', size=40):
    pm = QPixmap(size, size)
    pm.fill(Qt.transparent)
    p = QPainter(pm)
    p.setRenderHint(QPainter.Antialiasing)
    c = QColor(color)
    s = float(size)
    p.setPen(Qt.NoPen)
    p.setBrush(c)

    def tri(x1, y1, x2, y2, x3, y3):
        p.drawPolygon(QPolygonF([QPointF(s * x1, s * y1), QPointF(s * x2, s * y2), QPointF(s * x3, s * y3)]))

    pen = QPen(c, s * 0.08, Qt.SolidLine, Qt.RoundCap, Qt.RoundJoin)
    if kind == 'play':
        tri(.32, .2, .32, .8, .8, .5)
    elif kind == 'pause':
        p.drawRoundedRect(QRectF(s * .28, s * .2, s * .14, s * .6), 2, 2)
        p.drawRoundedRect(QRectF(s * .58, s * .2, s * .14, s * .6), 2, 2)
    elif kind == 'prev':
        p.drawRect(QRectF(s * .24, s * .25, s * .08, s * .5))
        tri(.74, .25, .74, .75, .34, .5)
    elif kind == 'next':
        p.drawRect(QRectF(s * .68, s * .25, s * .08, s * .5))
        tri(.26, .25, .26, .75, .66, .5)
    elif kind in ('vol', 'mute'):
        path = QPainterPath()
        path.moveTo(s * .16, s * .4)
        path.lineTo(s * .3, s * .4)
        path.lineTo(s * .48, s * .24)
        path.lineTo(s * .48, s * .76)
        path.lineTo(s * .3, s * .6)
        path.lineTo(s * .16, s * .6)
        path.closeSubpath()
        p.drawPath(path)
        p.setBrush(Qt.NoBrush)
        p.setPen(pen)
        if kind == 'vol':
            p.drawArc(QRectF(s * .42, s * .32, s * .2, s * .36), -50 * 16, 100 * 16)
            p.drawArc(QRectF(s * .44, s * .22, s * .34, s * .56), -50 * 16, 100 * 16)
        else:
            p.drawLine(QPointF(s * .6, s * .38), QPointF(s * .82, s * .62))
            p.drawLine(QPointF(s * .82, s * .38), QPointF(s * .6, s * .62))
    elif kind in ('full', 'unfull'):
        p.setBrush(Qt.NoBrush)
        p.setPen(pen)
        a, b, L = s * .22, s * .78, s * .18
        for (x, y, dx, dy) in ((a, a, 1, 1), (b, a, -1, 1), (a, b, 1, -1), (b, b, -1, -1)):
            if kind == 'unfull':
                x, y = x + dx * L, y + dy * L
                dx, dy = -dx, -dy
            p.drawLine(QPointF(x, y), QPointF(x + dx * L, y))
            p.drawLine(QPointF(x, y), QPointF(x, y + dy * L))
    elif kind == 'shot':
        p.setBrush(Qt.NoBrush)
        p.setPen(pen)
        p.drawRoundedRect(QRectF(s * .18, s * .3, s * .64, s * .46), 4, 4)
        p.drawEllipse(QPointF(s * .5, s * .53), s * .12, s * .12)
        p.drawLine(QPointF(s * .38, s * .3), QPointF(s * .44, s * .22))
        p.drawLine(QPointF(s * .44, s * .22), QPointF(s * .56, s * .22))
        p.drawLine(QPointF(s * .56, s * .22), QPointF(s * .62, s * .3))
    elif kind == 'loop':
        p.setBrush(Qt.NoBrush)
        p.setPen(pen)
        p.drawArc(QRectF(s * .2, s * .26, s * .6, s * .48), 30 * 16, 300 * 16)
        p.setPen(Qt.NoPen)
        p.setBrush(c)
        tri(.72, .2, .86, .38, .66, .42)
    elif kind == 'back5':
        tri(.5, .26, .5, .74, .18, .5)
        tri(.82, .26, .82, .74, .5, .5)
    elif kind == 'fwd5':
        tri(.5, .26, .5, .74, .82, .5)
        tri(.18, .26, .18, .74, .5, .5)
    p.end()
    return QIcon(pm)


# ------------------------------------------------------------------ 控件
class SeekSlider(QSlider):
    """点哪跳哪；鼠标悬停显示那个位置的时间。"""
    seek = Signal(int)

    def __init__(self, parent=None):
        super().__init__(Qt.Horizontal, parent)
        self.setMouseTracking(True)
        self.setRange(0, 0)
        self.setFixedHeight(22)
        self.setCursor(Qt.PointingHandCursor)

    def _value_at(self, x):
        opt = QStyleOptionSlider()
        self.initStyleOption(opt)
        gr = self.style().subControlRect(QStyle.CC_Slider, opt, QStyle.SC_SliderGroove, self)
        hr = self.style().subControlRect(QStyle.CC_Slider, opt, QStyle.SC_SliderHandle, self)
        lo = gr.x() + hr.width() // 2
        hi = gr.right() - hr.width() // 2
        return QStyle.sliderValueFromPosition(self.minimum(), self.maximum(), int(x) - lo, max(1, hi - lo))

    def mousePressEvent(self, e):
        if e.button() == Qt.LeftButton and self.maximum() > 0:
            v = self._value_at(e.position().x())
            self.setValue(v)
            self.seek.emit(v)
            self.setSliderDown(True)
            e.accept()
            return
        super().mousePressEvent(e)

    def mouseMoveEvent(self, e):
        if self.maximum() > 0:
            v = self._value_at(e.position().x())
            if self.isSliderDown():
                self.setValue(v)
                self.seek.emit(v)
            QToolTip.showText(self.mapToGlobal(QPoint(int(e.position().x()), -28)), _fmt(v), self)
        super().mouseMoveEvent(e) if not self.isSliderDown() else None

    def mouseReleaseEvent(self, e):
        if self.isSliderDown():
            self.setSliderDown(False)
            e.accept()
            return
        super().mouseReleaseEvent(e)

    def wheelEvent(self, e):
        e.ignore()   # 滚轮留给音量，不误拖进度


class PosterView(QLabel):
    """没在播时显示封面和提示。"""

    def __init__(self, parent=None):
        super().__init__(parent)
        self.setAlignment(Qt.AlignCenter)
        self.setStyleSheet('background:#000; color:#9a9a9a; font-size:15px;')
        self.setSizePolicy(QSizePolicy.Ignored, QSizePolicy.Ignored)
        self._pm = None
        self._hint = '在左边选一个视频'

    def set_poster(self, pm, hint):
        self._pm = pm
        self._hint = hint
        self._update()

    def resizeEvent(self, e):
        super().resizeEvent(e)
        self._update()

    def _update(self):
        if self._pm is not None and not self._pm.isNull():
            pm = self._pm.scaled(self.size(), Qt.KeepAspectRatio, Qt.SmoothTransformation)
            p = QPainter(pm)
            p.setRenderHint(QPainter.Antialiasing)
            r = min(pm.width(), pm.height()) * 0.09
            cx, cy = pm.width() / 2, pm.height() / 2
            p.setPen(QPen(QColor(255, 255, 255, 38), 1))
            p.setBrush(QColor(26, 28, 32, 130))
            p.drawEllipse(QPointF(cx, cy), r, r)
            p.setPen(QPen(QColor(255, 255, 255, 56), 1))
            p.setBrush(Qt.NoBrush)
            p.drawArc(QRectF(cx - r + 1, cy - r + 1, 2 * r - 2, 2 * r - 2), 40 * 16, 100 * 16)
            p.setPen(Qt.NoPen)
            p.setBrush(QColor('#ffffff'))
            p.drawPolygon(QPolygonF([QPointF(cx - r * .3, cy - r * .45), QPointF(cx - r * .3, cy + r * .45),
                                     QPointF(cx + r * .5, cy)]))
            if self._hint:
                f = p.font()
                f.setPointSizeF(max(9.0, r / 3))
                p.setFont(f)
                p.setPen(QColor('#ece8e1'))
                p.drawText(QRectF(0, cy + r + 6, pm.width(), r), Qt.AlignHCenter | Qt.AlignTop, self._hint)
            p.end()
            self.setPixmap(pm)
        else:
            self.setPixmap(QPixmap())
            self.setText(self._hint)


class VideoBox(QWidget):
    """装 QVideoWidget 的黑底容器。拉伸模式下按显示器比例摆放画面并忽略原始比例，
    让 4:3 录像像游戏里一样横向拉满（1440×1080 拉伸到 16:9 屏）。"""

    def __init__(self, view, parent=None):
        super().__init__(parent)
        self.view = view
        view.setParent(self)
        self.stretch = False
        self.setAttribute(Qt.WA_StyledBackground, True)
        self.setStyleSheet('background:#000;')
        self.setMinimumSize(320, 180)

    def target_aspect(self):
        scr = self.screen() or QApplication.primaryScreen()
        g = scr.geometry() if scr else None
        if g is None or g.height() <= 0:
            return 16 / 9
        return g.width() / g.height()

    def set_stretch(self, on):
        self.stretch = bool(on)
        self.view.setAspectRatioMode(Qt.IgnoreAspectRatio if self.stretch else Qt.KeepAspectRatio)
        self._place()

    def resizeEvent(self, e):
        super().resizeEvent(e)
        self._place()

    def _place(self):
        w, h = self.width(), self.height()
        if not self.stretch or w <= 0 or h <= 0:
            self.view.setGeometry(0, 0, w, h)
            return
        a = self.target_aspect()
        if w / h > a:
            vw, vh = int(round(h * a)), h
        else:
            vw, vh = w, int(round(w / a))
        self.view.setGeometry((w - vw) // 2, (h - vh) // 2, vw, vh)


class Player(QWidget):
    prevClip = Signal()
    nextClip = Signal()
    pickClip = Signal(str)          # 本场其他视频
    favToggled = Signal()
    fullscreenRequested = Signal(bool)
    volumeChanged = Signal(int)
    message = Signal(str)
    stretchChanged = Signal(bool)
    videoSize = Signal(str, int, int)   # 路径、真实宽、高（从解码出来的画面读）

    def __init__(self, parent=None):
        super().__init__(parent)
        self.setObjectName('playerPanel')
        self.setFocusPolicy(Qt.StrongFocus)
        self.player = QMediaPlayer(self)
        self.audio = QAudioOutput(self)
        self.player.setAudioOutput(self.audio)
        self._path = ''
        self._poster_pm = None
        self._fs = False
        self._last_evt = None
        self._rate = 1.0

        # ---- 画面
        self.view = QVideoWidget(self)
        self.view.setStyleSheet('background:#000;')
        self.view.setAspectRatioMode(Qt.KeepAspectRatio)
        self.player.setVideoOutput(self.view)
        self.vbox = VideoBox(self.view, self)
        self._size_sent = ''
        self.view.videoSink().videoFrameChanged.connect(self._frame)
        self.poster = PosterView(self)
        self.stack = QStackedWidget()
        self.stack.addWidget(self.poster)
        self.stack.addWidget(self.vbox)
        self.stack.setStyleSheet('background:#000;')

        # ---- 标题区（全屏时隐藏）
        self.header = QWidget()
        hl = QVBoxLayout(self.header)
        hl.setContentsMargins(0, 0, 0, 0)
        hl.setSpacing(2)
        self.title = QLabel('无畏契约精彩瞬间')
        self.title.setObjectName('playerTitle')
        self.title.setSizePolicy(QSizePolicy.Ignored, QSizePolicy.Preferred)
        self.btn_fav = QPushButton('☆ 收藏')
        self.btn_fav.setObjectName('ghost')
        self.btn_fav.setCursor(Qt.PointingHandCursor)
        self.btn_fav.clicked.connect(self.favToggled)
        self.btn_fav.hide()
        head = QHBoxLayout()
        head.setContentsMargins(14, 10, 14, 0)
        head.addWidget(self.title, 1)
        head.addWidget(self.btn_fav)
        hl.addLayout(head)
        self.info = QLabel('')
        self.info.setObjectName('playerInfo')
        self.info.setTextFormat(Qt.RichText)
        self.info.setWordWrap(True)
        self.info.setContentsMargins(14, 0, 14, 4)
        hl.addWidget(self.info)
        self.same_box = FlowBox(margins=(14, 0, 14, 6), hspacing=6, vspacing=4)
        self.same_lay = self.same_box.flow   # 本场视频按钮放不下就换行
        hl.addWidget(self.same_box)
        self.same_box.hide()

        # ---- 控制条
        self.bar = QWidget()
        self.bar.setObjectName('playerBar')
        self.slider = SeekSlider()
        self.slider.seek.connect(self._seek_to)
        self.time = QLabel('0:00 / 0:00')
        self.time.setObjectName('time')

        def tb(kind, tip, cb, checkable=False):
            b = QPushButton()
            b.setObjectName('tool')
            b.setIcon(icon(kind))
            b.setIconSize(b.iconSize() * 1.3)
            b.setToolTip(tip)
            b.setCursor(Qt.PointingHandCursor)
            b.setFocusPolicy(Qt.NoFocus)
            b.setCheckable(checkable)
            b.clicked.connect(cb)
            b.setFixedSize(34, 30)
            return b

        self._ic = {k: icon(k) for k in ('play', 'pause', 'vol', 'mute', 'full', 'unfull')}
        self.btn_play = tb('play', '播放 / 暂停（空格，或单击画面）', self.toggle)
        self.btn_play.setObjectName('playBtn')
        self.btn_play.setFixedSize(46, 30)
        self.btn_prevc = tb('prev', '上一个视频（PageUp）', lambda: self.prevClip.emit())
        self.btn_nextc = tb('next', '下一个视频（PageDown）', lambda: self.nextClip.emit())
        self.btn_back = tb('back5', '快退 5 秒（←）', lambda: self.step(-5000))
        self.btn_fwd = tb('fwd5', '快进 5 秒（→）', lambda: self.step(5000))
        self.btn_fprev = QPushButton('‹帧')
        self.btn_fnext = QPushButton('帧›')
        for b, tip, d in ((self.btn_fprev, '后退一帧（,）', -FRAME_MS), (self.btn_fnext, '前进一帧（.）', FRAME_MS)):
            b.setObjectName('tool')
            b.setToolTip(tip)
            b.setFocusPolicy(Qt.NoFocus)
            b.setCursor(Qt.PointingHandCursor)
            b.clicked.connect(lambda _=False, d=d: self.frame_step(d))
        self.btn_speed = QPushButton('1.0x')
        self.btn_speed.setObjectName('tool')
        self.btn_speed.setToolTip('播放速度（[ 减速，] 加速，\\ 恢复）')
        self.btn_speed.setFocusPolicy(Qt.NoFocus)
        self.btn_speed.setCursor(Qt.PointingHandCursor)
        m = QMenu(self.btn_speed)
        for s in SPEEDS:
            m.addAction('%gx' % s, lambda s=s: self.set_rate(s))
        self.btn_speed.setMenu(m)
        self.btn_loop = tb('loop', '单个循环（R）', self._loop_changed, checkable=True)
        self.btn_auto = QPushButton('连播')
        self.btn_auto.setObjectName('tool')
        self.btn_auto.setCheckable(True)
        self.btn_auto.setToolTip('播完自动播下一个')
        self.btn_auto.setFocusPolicy(Qt.NoFocus)
        self.btn_auto.setCursor(Qt.PointingHandCursor)
        self.btn_stretch = QPushButton('拉伸')
        self.btn_stretch.setObjectName('tool')
        self.btn_stretch.setCheckable(True)
        self.btn_stretch.setToolTip('按显示器比例拉伸画面，4:3 录像显示成游戏里的拉伸效果（A）')
        self.btn_stretch.setFocusPolicy(Qt.NoFocus)
        self.btn_stretch.setCursor(Qt.PointingHandCursor)
        self.btn_stretch.toggled.connect(self._stretch_toggled)
        self.btn_shot = tb('shot', '截图（S），保存到「图片\\无畏契约精彩瞬间截图」', self.screenshot)
        self.osd = QLabel('')
        self.osd.setObjectName('osd')
        self._osd_timer = QTimer(self, singleShot=True, interval=1600)
        self._osd_timer.timeout.connect(lambda: self.osd.setText(''))
        self.btn_mute = tb('vol', '静音（M）', self.toggle_mute)
        self.vol = QSlider(Qt.Horizontal)
        self.vol.setRange(0, 100)
        self.vol.setValue(80)
        self.vol.setFixedWidth(90)
        self.vol.setToolTip('音量（↑ ↓ 或在画面上滚动滚轮）')
        self.vol.setFocusPolicy(Qt.NoFocus)
        self.vol_lbl = QLabel('80')
        self.vol_lbl.setObjectName('time')
        self.vol_lbl.setFixedWidth(28)
        self.btn_full = tb('full', '全屏（F / Enter / 双击画面，Esc 退出）', self.toggle_fullscreen)

        r1 = QHBoxLayout()
        r1.setContentsMargins(12, 6, 12, 0)
        r1.addWidget(self.slider, 1)
        r1.addWidget(self.time)
        r2 = QHBoxLayout()
        r2.setContentsMargins(10, 2, 10, 8)
        r2.setSpacing(4)
        for w in (self.btn_play, self.btn_prevc, self.btn_nextc, self.btn_back, self.btn_fwd,
                  self.btn_fprev, self.btn_fnext, self.btn_speed, self.btn_loop, self.btn_auto, self.btn_stretch,
                  self.btn_shot):
            r2.addWidget(w)
        for w in (self.btn_fprev, self.btn_fnext, self.btn_speed, self.btn_auto, self.btn_stretch):
            w.setFixedHeight(30)
        self.btn_speed.setFixedWidth(48)
        self.vol_lbl.setFixedWidth(30)
        r2.addSpacing(6)
        r2.addWidget(self.osd, 1)
        r2.addWidget(self.btn_mute)
        r2.addWidget(self.vol)
        r2.addWidget(self.vol_lbl)
        r2.addWidget(self.btn_full)
        self.bar.setMinimumWidth(300)   # 按钮会随宽度自动隐藏，不让控制条把播放器撑宽
        bl = QVBoxLayout(self.bar)
        bl.setContentsMargins(0, 0, 0, 0)
        bl.setSpacing(0)
        bl.addLayout(r1)
        bl.addLayout(r2)

        lay = QVBoxLayout(self)
        lay.setContentsMargins(0, 0, 0, 0)
        lay.setSpacing(4)
        lay.addWidget(self.header)
        lay.addWidget(self.stack, 1)
        lay.addWidget(self.bar)

        self.vol.valueChanged.connect(self._vol)
        self.player.positionChanged.connect(self._pos)
        self.player.durationChanged.connect(self._dur)
        self.player.playbackStateChanged.connect(self._state)
        self.player.mediaStatusChanged.connect(self._media_status)
        self.player.errorOccurred.connect(self._error)

        # 单击 / 双击区分：单击延迟一点执行，双击时取消
        self._click_timer = QTimer(self, singleShot=True)
        self._click_timer.setInterval(QApplication.doubleClickInterval() if QApplication.instance() else 250)
        self._click_timer.timeout.connect(self._single_click)
        # 全屏下控制条自动隐藏
        self._idle = QTimer(self, singleShot=True, interval=2500)
        self._idle.timeout.connect(self._hide_bar)
        self._cursor_hidden = False

        self._set_enabled(False)
        QApplication.instance().installEventFilter(self)

    def resizeEvent(self, e):
        super().resizeEvent(e)
        w = self.width()
        # 播放器窄的时候少放几个按钮，免得挤在一起（快捷键照样能用）
        for btn, need in ((self.btn_fprev, 760), (self.btn_fnext, 760), (self.btn_back, 680),
                          (self.btn_fwd, 680), (self.btn_loop, 600), (self.btn_shot, 560),
                          (self.btn_stretch, 520), (self.btn_auto, 500), (self.vol_lbl, 470), (self.btn_speed, 440)):
            btn.setVisible(w >= need)
        self.vol.setFixedWidth(90 if w >= 640 else 56)

    # ------------------------------------------------------------ 事件
    def _over_video(self):
        if not self.stack.isVisible():
            return False
        w = self.stack
        return w.rect().contains(w.mapFromGlobal(QCursor.pos()))

    def _mine(self, obj):
        win = self.window()
        if isinstance(obj, QWidget):
            return obj.window() is win
        if isinstance(obj, QWindow):
            return QApplication.activeWindow() is win
        return False

    def _typing(self):
        w = QApplication.focusWidget()
        return isinstance(w, (QLineEdit, QTextEdit, QPlainTextEdit, QAbstractSpinBox)) or \
            (isinstance(w, QComboBox) and w.isEditable())

    def eventFilter(self, obj, e):
        t = e.type()
        if t not in (QEvent.MouseButtonPress, QEvent.MouseButtonRelease, QEvent.MouseButtonDblClick,
                     QEvent.Wheel, QEvent.MouseMove, QEvent.KeyPress, QEvent.ShortcutOverride):
            return False
        if not self._mine(obj) or QApplication.activePopupWidget() is not None or QApplication.activeModalWidget():
            return False
        if t == QEvent.MouseMove:
            if self._fs:
                self._wake()
            return False
        if t in (QEvent.MouseButtonPress, QEvent.MouseButtonRelease, QEvent.MouseButtonDblClick, QEvent.Wheel):
            if not self._over_video() or self.player.source().isEmpty():
                return False
            if t == QEvent.MouseButtonDblClick and e.button() == Qt.LeftButton:
                self._click_timer.stop()
                self.toggle_fullscreen()
                return True
            if t == QEvent.MouseButtonRelease and e.button() == Qt.LeftButton:
                self.setFocus()
                self._click_timer.start()
                return True
            if t == QEvent.MouseButtonPress:
                if e.button() == Qt.RightButton:
                    return False
                return True
            if t == QEvent.Wheel:
                d = e.angleDelta().y()
                if d:
                    self.set_volume(self.vol.value() + (5 if d > 0 else -5))
                return True
            return False
        # 键盘
        if self._typing():
            return False
        handled = self._key(e, test=(t == QEvent.ShortcutOverride))
        if handled and t == QEvent.ShortcutOverride:
            e.accept()
        return handled

    def _player_focus(self):
        """方向键：全屏、焦点在播放器上时控制播放；焦点在视频列表时留给列表翻页。"""
        if self._fs:
            return True
        w = QApplication.focusWidget()
        return w is None or w is self or self.isAncestorOf(w) or not isinstance(w, QAbstractItemView)

    def _key(self, e, test=False):
        k, mod = e.key(), e.modifiers()
        if mod & (Qt.ControlModifier | Qt.AltModifier):
            return False
        has = not self.player.source().isEmpty()
        acts = {
            Qt.Key_Space: self.toggle,
            Qt.Key_F: self.toggle_fullscreen,
            Qt.Key_Return: self.toggle_fullscreen,
            Qt.Key_Enter: self.toggle_fullscreen,
            Qt.Key_M: self.toggle_mute,
            Qt.Key_J: lambda: self.step(-10000),
            Qt.Key_L: lambda: self.step(10000),
            Qt.Key_Comma: lambda: self.frame_step(-FRAME_MS),
            Qt.Key_Period: lambda: self.frame_step(FRAME_MS),
            Qt.Key_BracketLeft: lambda: self.change_rate(-1),
            Qt.Key_BracketRight: lambda: self.change_rate(1),
            Qt.Key_Backslash: lambda: self.set_rate(1.0),
            Qt.Key_S: self.screenshot,
            Qt.Key_A: self.btn_stretch.toggle,
            Qt.Key_R: lambda: (self.btn_loop.toggle(), self._loop_changed()),
            Qt.Key_PageUp: self.prevClip.emit,
            Qt.Key_PageDown: self.nextClip.emit,
        }
        if k == Qt.Key_Escape:
            if not self._fs:
                return False
            if not test:
                self.set_fullscreen(False)
            return True
        if k in (Qt.Key_Left, Qt.Key_Right, Qt.Key_Up, Qt.Key_Down):
            if not self._player_focus() or not has:
                return False
            if not test:
                small = 1000 if mod & Qt.ShiftModifier else 5000
                {Qt.Key_Left: lambda: self.step(-small), Qt.Key_Right: lambda: self.step(small),
                 Qt.Key_Up: lambda: self.set_volume(self.vol.value() + 5),
                 Qt.Key_Down: lambda: self.set_volume(self.vol.value() - 5)}[k]()
            return True
        if Qt.Key_0 <= k <= Qt.Key_9 and has and self._player_focus():
            if not test and self.player.duration() > 0:
                self._seek_to(int(self.player.duration() * (k - Qt.Key_0) / 10))
            return True
        if k in (Qt.Key_PageUp, Qt.Key_PageDown) and not self._player_focus():
            return False
        fn = acts.get(k)
        if fn is None:
            return False
        if k not in (Qt.Key_PageUp, Qt.Key_PageDown) and not has:
            return False
        if not test:
            fn()
        return True

    def _single_click(self):
        self.toggle()

    # ------------------------------------------------------------ 全屏
    def toggle_fullscreen(self):
        if self.player.source().isEmpty() and not self._fs:
            return
        self.set_fullscreen(not self._fs)

    def set_fullscreen(self, on):
        if on == self._fs:
            return
        self._fs = on
        self.header.setVisible(not on)
        self.btn_full.setIcon(self._ic['unfull' if on else 'full'])
        self.layout().setSpacing(0 if on else 4)
        self.fullscreenRequested.emit(on)
        if on:
            self.stack.setCurrentWidget(self.vbox)
            self.setFocus()
            self._wake()
        else:
            self._idle.stop()
            self.bar.show()
            self._show_cursor()

    def is_fullscreen(self):
        return self._fs

    def _wake(self):
        self.bar.show()
        self._show_cursor()
        self._idle.start()

    def _hide_bar(self):
        if not self._fs:
            return
        if self.player.playbackState() != QMediaPlayer.PlayingState:
            return
        if self.bar.rect().contains(self.bar.mapFromGlobal(QCursor.pos())) and self.bar.isVisible():
            self._idle.start()
            return
        self.bar.hide()
        if not self._cursor_hidden:
            QApplication.setOverrideCursor(Qt.BlankCursor)
            self._cursor_hidden = True

    def _show_cursor(self):
        if self._cursor_hidden:
            QApplication.restoreOverrideCursor()
            self._cursor_hidden = False

    # ------------------------------------------------------------ 状态
    def _set_enabled(self, on):
        for w in (self.btn_play, self.btn_back, self.btn_fwd, self.btn_fprev, self.btn_fnext,
                  self.btn_full, self.slider, self.btn_shot):
            w.setEnabled(on)

    def show_osd(self, text):
        self.osd.setText(text)
        self._osd_timer.start()
        if self._fs:
            self._wake()

    # ------------------------------------------------------------ 拉伸 / 真实分辨率
    def set_stretch(self, on):
        self.btn_stretch.setChecked(bool(on))
        self.vbox.set_stretch(on)

    def _stretch_toggled(self, on):
        self.vbox.set_stretch(on)
        self.show_osd('拉伸显示' if on else '原始比例')
        self.stretchChanged.emit(on)

    def _frame(self, f):
        if not self._path or self._size_sent == self._path or not f.isValid():
            return
        sz = f.size()
        if sz.width() > 0 and sz.height() > 0:
            self._size_sent = self._path
            self.videoSize.emit(self._path, sz.width(), sz.height())

    def load(self, path, title, info_html, poster_pm, autoplay=True):
        self._path = path
        self._size_sent = ''
        self.title.setText(title)
        self.info.setText(info_html)
        self.btn_fav.show()
        self._poster_pm = poster_pm
        self.player.stop()
        self.player.setSource(QUrl.fromLocalFile(path))
        self.player.setPlaybackRate(self._rate)
        self._set_enabled(True)
        self.slider.setValue(0)
        if autoplay:
            self.play()
        else:
            self._show_poster('单击画面或按空格播放')

    def clear(self):
        self.stop()
        self._path = ''
        self.title.setText('无畏契约精彩瞬间')
        self.info.setText('')
        self.btn_fav.hide()
        self.same_box.hide()
        self._poster_pm = None
        self._show_poster('在左边选一个视频')
        self._set_enabled(False)

    def set_fav(self, on):
        self.btn_fav.setText('★ 已收藏' if on else '☆ 收藏')

    def set_poster(self, pm):
        self._poster_pm = pm
        if self.stack.currentWidget() is self.poster:
            self.poster.set_poster(pm, self.poster._hint)

    def set_same_match(self, items, current):
        while self.same_lay.count() > 0:
            w = self.same_lay.takeAt(0).widget()
            if w:
                w.deleteLater()
        if len(items) <= 1:
            self.same_box.hide()
            return
        lab = QLabel('本场：')
        lab.setObjectName('sub')
        self.same_lay.insertWidget(0, lab)
        for i, (path, label) in enumerate(items, start=1):
            b = QPushButton(label)
            b.setObjectName('chip')
            b.setCheckable(True)
            b.setChecked(path == current)
            b.setCursor(Qt.PointingHandCursor)
            b.setFocusPolicy(Qt.NoFocus)
            b.clicked.connect(lambda _=False, p=path: self.pickClip.emit(p))
            self.same_lay.insertWidget(i, b)
        self.same_box.show()

    def _show_poster(self, hint):
        self.poster.set_poster(self._poster_pm, hint)
        if not self._fs:
            self.stack.setCurrentWidget(self.poster)

    # ------------------------------------------------------------ 播放控制
    def play(self):
        if self.player.source().isEmpty():
            return
        if self.player.mediaStatus() == QMediaPlayer.EndOfMedia:
            self.player.setPosition(0)
        self.stack.setCurrentWidget(self.vbox)
        self.player.play()

    def pause(self):
        if self.player.playbackState() == QMediaPlayer.PlayingState:
            self.player.pause()

    def stop(self):
        self.player.stop()
        self.player.setSource(QUrl())

    def toggle(self):
        if self.player.source().isEmpty():
            return
        if self.player.playbackState() == QMediaPlayer.PlayingState:
            self.player.pause()
            self.show_osd('暂停')
        else:
            self.play()

    def _seek_to(self, ms):
        if self.player.source().isEmpty():
            return
        self.stack.setCurrentWidget(self.vbox)
        self.player.setPosition(max(0, min(self.player.duration(), int(ms))))

    def step(self, ms):
        if self.player.source().isEmpty():
            return
        self._seek_to(self.player.position() + ms)
        self.show_osd(('快进 ' if ms > 0 else '快退 ') + '%g 秒' % (abs(ms) / 1000))

    def frame_step(self, ms):
        if self.player.source().isEmpty():
            return
        self.player.pause()
        self._seek_to(self.player.position() + ms)
        self.show_osd('上一帧' if ms < 0 else '下一帧')

    def set_rate(self, r):
        self._rate = r
        self.player.setPlaybackRate(r)
        self.btn_speed.setText('%gx' % r if r != 1 else '1.0x')
        self.show_osd('速度 %gx' % r)

    def change_rate(self, d):
        try:
            i = SPEEDS.index(self._rate)
        except ValueError:
            i = SPEEDS.index(1.0)
        self.set_rate(SPEEDS[max(0, min(len(SPEEDS) - 1, i + d))])

    def _loop_changed(self):
        on = self.btn_loop.isChecked()
        self.player.setLoops(QMediaPlayer.Infinite if on else 1)
        self.show_osd('单个循环：开' if on else '单个循环：关')

    def set_volume(self, v):
        v = max(0, min(100, int(v)))
        if self.audio.isMuted():
            self.audio.setMuted(False)
            self.btn_mute.setIcon(self._ic['vol'])
        self.vol.setValue(v)
        self.show_osd('音量 %d%%' % v)

    def _vol(self, v):
        self.audio.setVolume(v / 100)
        self.vol_lbl.setText(str(v))
        self.volumeChanged.emit(v)

    def toggle_mute(self):
        m = not self.audio.isMuted()
        self.audio.setMuted(m)
        self.btn_mute.setIcon(self._ic['mute' if m else 'vol'])
        self.show_osd('静音' if m else '取消静音')

    def screenshot(self):
        if self.player.source().isEmpty():
            return
        try:
            frame = self.view.videoSink().videoFrame()
            img = frame.toImage() if frame.isValid() else None
        except Exception:
            img = None
        if img is None or img.isNull():
            self.show_osd('截图失败：画面还没出来')
            return
        if self.vbox.stretch:   # 拉伸模式下截图也按显示器比例拉伸，和看到的一样
            a = self.vbox.target_aspect()
            nw = int(round(img.height() * a))
            if abs(nw - img.width()) > 2:
                img = img.scaled(nw, img.height(), Qt.IgnoreAspectRatio, Qt.SmoothTransformation)
        d = shot_dir()
        os.makedirs(d, exist_ok=True)
        base = os.path.splitext(os.path.basename(self._path))[0]
        name = '%s_%s_%s.png' % (base, _fmt(self.player.position()).replace(':', '-'),
                                 time.strftime('%H%M%S'))
        p = os.path.join(d, name)
        if img.save(p):
            self.show_osd('已截图')
            self.message.emit('截图已保存：' + p)
        else:
            self.show_osd('截图保存失败')

    # ------------------------------------------------------------ 回调
    def _pos(self, p):
        if not self.slider.isSliderDown():
            self.slider.setValue(p)
        self.time.setText('%s / %s' % (_fmt(p), _fmt(self.player.duration())))

    def _dur(self, d):
        self.slider.setRange(0, d)
        self.time.setText('%s / %s' % (_fmt(self.player.position()), _fmt(d)))

    def _state(self, s):
        self.btn_play.setIcon(self._ic['pause' if s == QMediaPlayer.PlayingState else 'play'])
        if self._fs:
            self._wake()

    def _media_status(self, st):
        if st == QMediaPlayer.EndOfMedia:
            if self.btn_auto.isChecked():
                QTimer.singleShot(300, self.nextClip.emit)
            elif self._fs:
                self._wake()
            else:
                self._show_poster('播放完毕，单击重播')

    def _error(self, e, s):
        import logging
        logging.getLogger('valmoments').warning('播放失败 %s：%s (%s)', self._path, s, e)
        if self._fs:
            self.set_fullscreen(False)
        self._show_poster('无法播放这个视频：%s' % (s or '未知错误'))
