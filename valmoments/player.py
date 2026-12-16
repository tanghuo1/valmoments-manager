# -*- coding: utf-8 -*-
"""内置播放器：封面预览、播放/暂停、进度条、逐帧、倍速、音量、全屏、上一个/下一个、本场其他视频。"""
from PySide6.QtCore import QEvent, Qt, QTimer, QUrl, Signal
from PySide6.QtGui import QColor, QIcon, QKeySequence, QPainter, QPixmap, QPolygonF, QShortcut
from PySide6.QtCore import QPointF
from PySide6.QtMultimedia import QAudioOutput, QMediaPlayer
from PySide6.QtMultimediaWidgets import QVideoWidget
from PySide6.QtWidgets import (QApplication, QCheckBox, QComboBox, QFrame, QHBoxLayout, QLabel,
                               QLineEdit, QPushButton, QScrollArea, QSizePolicy, QSlider,
                               QStackedWidget, QStyle, QVBoxLayout, QWidget)

FRAME_MS = 17  # 约 60fps 一帧


def _fmt(ms):
    s = max(0, int(ms // 1000))
    return '%d:%02d' % (s // 60, s % 60)


def _icon(kind, color='#ece8e1', size=32):
    pm = QPixmap(size, size)
    pm.fill(Qt.transparent)
    p = QPainter(pm)
    p.setRenderHint(QPainter.Antialiasing)
    p.setPen(Qt.NoPen)
    p.setBrush(QColor(color))
    s = size
    if kind == 'play':
        p.drawPolygon(QPolygonF([QPointF(s * .3, s * .2), QPointF(s * .3, s * .8), QPointF(s * .8, s * .5)]))
    else:
        p.drawRoundedRect(int(s * .26), int(s * .2), int(s * .16), int(s * .6), 2, 2)
        p.drawRoundedRect(int(s * .58), int(s * .2), int(s * .16), int(s * .6), 2, 2)
    p.end()
    return QIcon(pm)


class VideoView(QVideoWidget):
    doubleClicked = Signal()
    clicked = Signal()

    def mouseDoubleClickEvent(self, e):
        self.doubleClicked.emit()

    def mouseReleaseEvent(self, e):
        if e.button() == Qt.LeftButton:
            self.clicked.emit()
        super().mouseReleaseEvent(e)

    def keyPressEvent(self, e):
        if e.key() == Qt.Key_Escape and self.isFullScreen():
            self.setFullScreen(False)
        else:
            super().keyPressEvent(e)


class PosterView(QLabel):
    """没在播时显示封面，点一下开始播。"""
    clicked = Signal()

    def __init__(self, parent=None):
        super().__init__(parent)
        self.setAlignment(Qt.AlignCenter)
        self.setStyleSheet('background:#000; color:#8a96a3; font-size:15px;')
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
            self.setPixmap(pm)
        else:
            self.setPixmap(QPixmap())
            self.setText(self._hint)

    def mouseReleaseEvent(self, e):
        if e.button() == Qt.LeftButton:
            self.clicked.emit()


class Player(QWidget):
    prevClip = Signal()
    nextClip = Signal()
    pickClip = Signal(str)       # 本场其他视频
    favToggled = Signal()

    def __init__(self, parent=None):
        super().__init__(parent)
        self.setObjectName('playerPanel')
        self.player = QMediaPlayer(self)
        self.audio = QAudioOutput(self)
        self.player.setAudioOutput(self.audio)
        self.audio.setVolume(0.8)
        self._path = ''
        self._poster_pm = None

        self.view = VideoView(self)
        self.view.setMinimumSize(320, 180)
        self.view.setStyleSheet('background:#000;')
        self.player.setVideoOutput(self.view)
        self.view.doubleClicked.connect(self.toggle_fullscreen)
        self.view.clicked.connect(self.toggle)
        self.poster = PosterView(self)
        self.poster.clicked.connect(self.play)
        self.stack = QStackedWidget()
        self.stack.addWidget(self.poster)
        self.stack.addWidget(self.view)

        # 标题 + 战绩条
        self.title = QLabel('无畏契约精彩瞬间')
        self.title.setObjectName('playerTitle')
        self.btn_fav = QPushButton('☆ 收藏')
        self.btn_fav.setObjectName('ghost')
        self.btn_fav.setCursor(Qt.PointingHandCursor)
        self.btn_fav.clicked.connect(self.favToggled)
        self.btn_fav.hide()
        head = QHBoxLayout()
        head.setContentsMargins(14, 10, 14, 0)
        head.addWidget(self.title, 1)
        head.addWidget(self.btn_fav)
        self.info = QLabel('')
        self.info.setObjectName('playerInfo')
        self.info.setTextFormat(Qt.RichText)
        self.info.setContentsMargins(14, 0, 14, 4)

        # 本场其他视频
        self.same_box = QWidget()
        self.same_lay = QHBoxLayout(self.same_box)
        self.same_lay.setContentsMargins(14, 0, 14, 6)
        self.same_lay.setSpacing(6)
        self.same_lay.addStretch()

        self._ic_play, self._ic_pause = _icon('play'), _icon('pause')
        self.btn_play = QPushButton(self._ic_play, '')
        self.btn_play.setObjectName('playBtn')
        self.btn_play.setToolTip('播放 / 暂停（空格）')
        self.btn_prevc = QPushButton('上一个')
        self.btn_prevc.setToolTip('上一个视频（PageUp）')
        self.btn_nextc = QPushButton('下一个')
        self.btn_nextc.setToolTip('下一个视频（PageDown）')
        self.btn_prev = QPushButton('‹ 帧')
        self.btn_prev.setToolTip('后退一帧（,）')
        self.btn_next = QPushButton('帧 ›')
        self.btn_next.setToolTip('前进一帧（.）')
        self.btn_full = QPushButton('全屏')
        self.btn_full.setToolTip('全屏（F / 双击画面，Esc 退出）')
        self.slider = QSlider(Qt.Horizontal)
        self.slider.setRange(0, 0)
        self.time = QLabel('0:00 / 0:00')
        self.time.setObjectName('time')
        self.speed = QComboBox()
        for s in ('0.25x', '0.5x', '0.75x', '1x', '1.25x', '1.5x', '2x'):
            self.speed.addItem(s)
        self.speed.setCurrentText('1x')
        self.speed.setToolTip('播放速度')
        self.speed.setFixedWidth(76)
        self.vol = QSlider(Qt.Horizontal)
        self.vol.setRange(0, 100)
        self.vol.setValue(80)
        self.vol.setFixedWidth(80)
        self.vol.setToolTip('音量')
        self.auto_next = QCheckBox('自动连播')
        self.auto_next.setToolTip('播完自动播下一个')

        r1 = QHBoxLayout()
        r1.setContentsMargins(12, 6, 12, 0)
        r1.addWidget(self.slider, 1)
        r1.addWidget(self.time)
        r2 = QHBoxLayout()
        r2.setContentsMargins(12, 4, 12, 10)
        r2.addWidget(self.btn_play)
        r2.addSpacing(4)
        for w in (self.btn_prevc, self.btn_nextc, self.btn_prev, self.btn_next):
            r2.addWidget(w)
        r2.addSpacing(8)
        r2.addWidget(self.speed)
        r2.addWidget(self.auto_next)
        r2.addStretch()
        r2.addSpacing(10)
        r2.addWidget(QLabel('音量'))
        r2.addWidget(self.vol)
        r2.addWidget(self.btn_full)

        lay = QVBoxLayout(self)
        lay.setContentsMargins(0, 0, 0, 0)
        lay.setSpacing(4)
        lay.addLayout(head)
        lay.addWidget(self.info)
        lay.addWidget(self.same_box)
        lay.addWidget(self.stack, 1)
        lay.addLayout(r1)
        lay.addLayout(r2)

        self.btn_play.clicked.connect(self.toggle)
        self.btn_prevc.clicked.connect(self.prevClip)
        self.btn_nextc.clicked.connect(self.nextClip)
        self.btn_prev.clicked.connect(lambda: self.step(-FRAME_MS))
        self.btn_next.clicked.connect(lambda: self.step(FRAME_MS))
        self.btn_full.clicked.connect(self.toggle_fullscreen)
        self.slider.sliderMoved.connect(self.player.setPosition)
        self.slider.sliderPressed.connect(lambda: self.player.setPosition(self.slider.value()))
        self.speed.currentTextChanged.connect(lambda t: self.player.setPlaybackRate(float(t[:-1])))
        self.vol.valueChanged.connect(lambda v: self.audio.setVolume(v / 100))
        self.player.positionChanged.connect(self._pos)
        self.player.durationChanged.connect(self._dur)
        self.player.playbackStateChanged.connect(self._state)
        self.player.mediaStatusChanged.connect(self._media_status)
        self.player.errorOccurred.connect(self._error)

        for key, fn, txt in ((Qt.Key_Space, self.toggle, ' '),
                             (Qt.Key_Left, lambda: self.step(-5000), None),
                             (Qt.Key_Right, lambda: self.step(5000), None),
                             (Qt.Key_Comma, lambda: self.step(-FRAME_MS), ','),
                             (Qt.Key_Period, lambda: self.step(FRAME_MS), '.'),
                             (Qt.Key_PageUp, self.prevClip.emit, None),
                             (Qt.Key_PageDown, self.nextClip.emit, None),
                             (Qt.Key_F, self.toggle_fullscreen, 'f')):
            sc = QShortcut(QKeySequence(key), parent or self)
            sc.setContext(Qt.WindowShortcut)
            sc.activated.connect(lambda fn=fn, txt=txt, key=key: self._guard(fn, txt, key))
        self._set_enabled(False)

    def _guard(self, fn, txt, key):
        """在输入框里打字时，快捷键不抢按键。"""
        w = QApplication.focusWidget()
        if isinstance(w, QLineEdit):
            if txt is not None:
                w.insert(txt)
            elif key == Qt.Key_Left:
                w.cursorBackward(False)
            elif key == Qt.Key_Right:
                w.cursorForward(False)
            return
        fn()

    def _set_enabled(self, on):
        for w in (self.btn_play, self.btn_prev, self.btn_next, self.btn_full, self.slider):
            w.setEnabled(on)

    # --------------------------------------------------------------
    def load(self, path, title, info_html, poster_pm, autoplay=True):
        """切换到一个视频。"""
        self._path = path
        self.title.setText(title)
        self.info.setText(info_html)
        self.btn_fav.show()
        self._poster_pm = poster_pm
        self.player.stop()
        self.player.setSource(QUrl.fromLocalFile(path))
        self._set_enabled(True)
        self.slider.setValue(0)
        if autoplay:
            self.play()
        else:
            self._show_poster('点击播放')

    def set_fav(self, on):
        self.btn_fav.setText('★ 已收藏' if on else '☆ 收藏')

    def set_poster(self, pm):
        self._poster_pm = pm
        if self.stack.currentWidget() is self.poster:
            self.poster.set_poster(pm, self.poster._hint)

    def set_same_match(self, items, current):
        """items: [(path, label)]，当前视频高亮。"""
        while self.same_lay.count() > 1:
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
            b.clicked.connect(lambda _=False, p=path: self.pickClip.emit(p))
            self.same_lay.insertWidget(i, b)
        self.same_box.show()

    def _show_poster(self, hint):
        self.poster.set_poster(self._poster_pm, hint)
        self.stack.setCurrentWidget(self.poster)

    def play(self):
        if self.player.source().isEmpty():
            return
        if self.player.mediaStatus() == QMediaPlayer.EndOfMedia:
            self.player.setPosition(0)
        self.stack.setCurrentWidget(self.view)
        self.player.play()

    def stop(self):
        self.player.stop()
        self.player.setSource(QUrl())

    def toggle(self):
        if self.player.source().isEmpty():
            return
        if self.player.playbackState() == QMediaPlayer.PlayingState:
            self.player.pause()
        else:
            self.play()

    def step(self, ms):
        if self.player.source().isEmpty():
            return
        if abs(ms) < 1000:
            self.player.pause()
            self.stack.setCurrentWidget(self.view)
        self.player.setPosition(max(0, min(self.player.duration(), self.player.position() + ms)))

    def toggle_fullscreen(self):
        if self.player.source().isEmpty():
            return
        self.stack.setCurrentWidget(self.view)
        self.view.setFullScreen(not self.view.isFullScreen())

    def _pos(self, p):
        if not self.slider.isSliderDown():
            self.slider.setValue(p)
        self.time.setText('%s / %s' % (_fmt(p), _fmt(self.player.duration())))

    def _dur(self, d):
        self.slider.setRange(0, d)
        self.time.setText('%s / %s' % (_fmt(self.player.position()), _fmt(d)))

    def _state(self, s):
        self.btn_play.setIcon(self._ic_pause if s == QMediaPlayer.PlayingState else self._ic_play)

    def _media_status(self, st):
        if st == QMediaPlayer.EndOfMedia:
            if self.view.isFullScreen() and not self.auto_next.isChecked():
                self.view.setFullScreen(False)
            if self.auto_next.isChecked():
                QTimer.singleShot(300, self.nextClip.emit)
            else:
                self._show_poster('播放完毕，点击重播')

    def _error(self, e, s):
        self._show_poster('无法播放这个视频：%s' % (s or '未知错误'))
