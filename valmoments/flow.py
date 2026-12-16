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
