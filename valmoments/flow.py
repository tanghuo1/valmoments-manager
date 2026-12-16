# -*- coding: utf-8 -*-
"""自动换行的布局：放不下就换到下一行，控件保持完整宽度，文字不会被挤掉。"""
from PySide6.QtCore import QPoint, QRect, QSize, Qt
from PySide6.QtWidgets import QLayout, QSizePolicy, QWidget


class FlowLayout(QLayout):
    def __init__(self, parent=None, margins=(0, 0, 0, 0), hspacing=8, vspacing=6):
        super().__init__(parent)
        self.setContentsMargins(*margins)
        self._items = []
        self._h = hspacing
        self._v = vspacing
        self._right = set()     # 靠右放的控件（如「排序」）

    def addWidget(self, w, right=False):
        super().addWidget(w)
        if right:
            self._right.add(id(w))

    def addItem(self, item):
        self._items.append(item)

    def count(self):
        return len(self._items)

    def itemAt(self, i):
        return self._items[i] if 0 <= i < len(self._items) else None

    def takeAt(self, i):
        if 0 <= i < len(self._items):
            it = self._items.pop(i)
            w = it.widget()
            if w is not None:
                self._right.discard(id(w))
            return it
        return None

    def insertWidget(self, i, w):
        self.addChildWidget(w)
        from PySide6.QtWidgets import QWidgetItem
        self._items.insert(max(0, min(i, len(self._items))), QWidgetItem(w))
        self.invalidate()

    def expandingDirections(self):
        return Qt.Orientations(0)

    def hasHeightForWidth(self):
        return True

    def heightForWidth(self, width):
        return self._do(QRect(0, 0, width, 0), True)

    def setGeometry(self, rect):
        super().setGeometry(rect)
        self._do(rect, False)

    def sizeHint(self):
        return self.minimumSize()

    def minimumSize(self):
        s = QSize()
        for it in self._items:
            s = s.expandedTo(it.minimumSize())
        m = self.contentsMargins()
        return s + QSize(m.left() + m.right(), m.top() + m.bottom())

    def _do(self, rect, test):
        m = self.contentsMargins()
        r = rect.adjusted(m.left(), m.top(), -m.right(), -m.bottom())
        rows, row, row_w = [], [], 0
        for it in self._items:
            w = it.widget()
            if w is not None and w.isHidden():
                continue
            sw = it.sizeHint().width()
            need = sw if not row else row_w + self._h + sw
            if row and need > r.width():
                rows.append(row)
                row, row_w = [], 0
                need = sw
            row.append(it)
            row_w = need
        if row:
            rows.append(row)
        y = r.y()
        for row in rows:
            lh = max(it.sizeHint().height() for it in row)
            if not test:
                left = [it for it in row if not (it.widget() is not None and id(it.widget()) in self._right)]
                right = [it for it in row if it not in left]
                x = r.x()
                for it in left:
                    sh = it.sizeHint()
                    it.setGeometry(QRect(QPoint(x, y + (lh - sh.height()) // 2), sh))
                    x += sh.width() + self._h
                x = r.right() + 1
                for it in reversed(right):
                    sh = it.sizeHint()
                    x -= sh.width()
                    it.setGeometry(QRect(QPoint(x, y + (lh - sh.height()) // 2), sh))
                    x -= self._h
            y += lh + self._v
        return (y - self._v if rows else y) - rect.y() + m.bottom()


class FlowBox(QWidget):
    """装 FlowLayout 的容器，高度随宽度变化（换行时自动变高）。"""

    def __init__(self, margins=(0, 0, 0, 0), hspacing=8, vspacing=6, parent=None):
        super().__init__(parent)
        self.flow = FlowLayout(self, margins, hspacing, vspacing)
        sp = QSizePolicy(QSizePolicy.Preferred, QSizePolicy.Preferred)
        sp.setHeightForWidth(True)
        self.setSizePolicy(sp)

    def hasHeightForWidth(self):
        return True

    def heightForWidth(self, w):
        return self.flow.heightForWidth(w)

    def sizeHint(self):
        w = self.width() if self.width() > 0 else 600
        return QSize(w, self.flow.heightForWidth(w))


# ------------------------------------------------------------------ 横向滚动的筛选条
from PySide6.QtCore import QEasingCurve, QPropertyAnimation, Signal  # noqa: E402
from PySide6.QtGui import QColor, QLinearGradient, QPainter, QPen  # noqa: E402
from PySide6.QtWidgets import QAbstractButton, QFrame, QHBoxLayout, QScrollArea  # noqa: E402


class _Chevron(QAbstractButton):
    """左右两端的小箭头：内容放不下时才出现，底下是渐隐。"""

    def __init__(self, direction, parent=None):
        super().__init__(parent)
        self.d = direction
        self.setFixedWidth(34)
        self.setCursor(Qt.PointingHandCursor)
        self.setFocusPolicy(Qt.NoFocus)
        self._hover = False
        self.bg = QColor('#272727')

    def enterEvent(self, e):
        self._hover = True
        self.update()

    def leaveEvent(self, e):
        self._hover = False
        self.update()

    def paintEvent(self, e):
        p = QPainter(self)
        p.setRenderHint(QPainter.Antialiasing)
        w, h = self.width(), self.height()
        g = QLinearGradient(0, 0, w, 0)
        c0 = QColor(self.bg)
        c1 = QColor(self.bg)
        c1.setAlpha(0)
        if self.d < 0:
            g.setColorAt(0.0, c0); g.setColorAt(0.55, c0); g.setColorAt(1.0, c1)
        else:
            g.setColorAt(0.0, c1); g.setColorAt(0.45, c0); g.setColorAt(1.0, c0)
        p.fillRect(self.rect(), g)
        cx = 12 if self.d < 0 else w - 12
        cy = h / 2
        p.setPen(QPen(QColor('#f2f2f2') if self._hover else QColor('#a8a8a8'), 1.6, Qt.SolidLine, Qt.RoundCap))
        s = 4
        if self.d < 0:
            p.drawLine(int(cx + s / 2), int(cy - s), int(cx - s / 2), int(cy))
            p.drawLine(int(cx - s / 2), int(cy), int(cx + s / 2), int(cy + s))
        else:
            p.drawLine(int(cx - s / 2), int(cy - s), int(cx + s / 2), int(cy))
            p.drawLine(int(cx + s / 2), int(cy), int(cx - s / 2), int(cy + s))
        p.end()


class ScrollStrip(QWidget):
    """一行固定高度的控件条。宽度不够时不换行、不挤压，而是可以左右滑动（滚轮 / 两端箭头），
    这样拖动播放器时这一行纹丝不动。"""

    def __init__(self, margins=(12, 0, 12, 6), spacing=8, parent=None):
        super().__init__(parent)
        outer = QHBoxLayout(self)
        outer.setContentsMargins(*margins)
        outer.setSpacing(0)
        self.area = QScrollArea(self)
        self.area.setFrameShape(QFrame.NoFrame)
        self.area.setHorizontalScrollBarPolicy(Qt.ScrollBarAlwaysOff)
        self.area.setVerticalScrollBarPolicy(Qt.ScrollBarAlwaysOff)
        self.area.setWidgetResizable(True)
        self.area.setStyleSheet('QScrollArea, QScrollArea > QWidget > QWidget { background:transparent; }')
        self.inner = QWidget()
        self.row = QHBoxLayout(self.inner)
        self.row.setContentsMargins(0, 0, 0, 0)
        self.row.setSpacing(spacing)
        self._tail = self.row.addStretch(1)
        self.area.setWidget(self.inner)
        outer.addWidget(self.area)
        self.left = _Chevron(-1, self)
        self.right = _Chevron(1, self)
        self.left.clicked.connect(lambda: self.scroll_by(-1))
        self.right.clicked.connect(lambda: self.scroll_by(1))
        self._m = margins
        self._anim = QPropertyAnimation(self.area.horizontalScrollBar(), b'value', self)
        self._anim.setDuration(220)
        self._anim.setEasingCurve(QEasingCurve.OutCubic)
        sb = self.area.horizontalScrollBar()
        sb.valueChanged.connect(self._sync_arrows)
        sb.rangeChanged.connect(lambda *_: self._sync_arrows())
        self._sync_arrows()

    def addWidget(self, w):
        # 每个控件保持自己的完整宽度，宽度不够时整行滑动，而不是把控件挤窄
        sp = w.sizePolicy()
        sp.setHorizontalPolicy(QSizePolicy.Fixed)
        w.setSizePolicy(sp)
        w.setMinimumWidth(0)
        self.row.insertWidget(self.row.count() - 1, w)

    def sizeHint(self):
        h = self.inner.sizeHint().height() + self._m[1] + self._m[3]
        return QSize(200, h)

    def minimumSizeHint(self):
        return QSize(80, self.sizeHint().height())

    def scroll_by(self, d):
        sb = self.area.horizontalScrollBar()
        step = max(120, int(self.area.viewport().width() * 0.6))
        target = max(sb.minimum(), min(sb.maximum(), sb.value() + d * step))
        self._anim.stop()
        self._anim.setStartValue(sb.value())
        self._anim.setEndValue(target)
        self._anim.start()

    def wheelEvent(self, e):
        sb = self.area.horizontalScrollBar()
        if sb.maximum() <= 0:
            return super().wheelEvent(e)
        d = e.angleDelta().y() or e.angleDelta().x()
        self.scroll_by(-1 if d > 0 else 1)
        e.accept()

    def resizeEvent(self, e):
        super().resizeEvent(e)
        self._place_arrows()
        self._sync_arrows()

    def _place_arrows(self):
        l, t, r, b = self._m
        h = self.height() - t - b
        self.left.setGeometry(l, t, self.left.width(), h)
        self.right.setGeometry(self.width() - r - self.right.width(), t, self.right.width(), h)

    def _sync_arrows(self):
        sb = self.area.horizontalScrollBar()
        self.left.setVisible(sb.value() > sb.minimum())
        self.right.setVisible(sb.value() < sb.maximum())
        self.left.raise_()
        self.right.raise_()
