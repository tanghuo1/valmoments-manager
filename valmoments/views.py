# -*- coding: utf-8 -*-
"""视频墙：虚拟化的列表模型 + 自绘卡片 / 列表行。几千个视频也只画看得见的那几个。"""
from PySide6.QtCore import QAbstractListModel, QModelIndex, QRect, QRectF, QSize, Qt, Signal
from PySide6.QtGui import QColor, QFont, QFontMetrics, QPainter, QPainterPath, QPen
from PySide6.QtWidgets import QAbstractItemView, QListView, QStyle, QStyledItemDelegate

try:
    from . import data
except ImportError:
    import data

ClipRole = Qt.UserRole + 1

C_BG = QColor('#16222e')
C_BG_HOVER = QColor('#1c2b39')
C_POSTER = QColor('#0b131b')
C_TEXT = QColor('#ece8e1')
C_SUB = QColor('#8a96a3')
C_RED = QColor('#ff4655')
C_WIN = QColor('#3ddc97')
C_LOSE = QColor('#ff6b6b')
KILL_COLORS = {5: QColor('#f5c451'), 4: QColor('#ff4655'), 3: QColor('#33b5e5')}
TYPE_COLORS = {'kill': QColor('#5b6b7a'), 'death': QColor('#4a4f57'), 'other': QColor('#4a5a68')}


def badge_text(c):
    if c.kills >= 3:
        return data.KILL_LABELS[c.kills]
    return (c.type_name or '视频').replace('时刻', '')


def badge_color(c):
    return KILL_COLORS.get(c.kills) or TYPE_COLORS.get(c.category, TYPE_COLORS['other'])


class ClipModel(QAbstractListModel):
    def __init__(self, thumbs, parent=None):
        super().__init__(parent)
        self.items = []
        self.favs = set()
        self.thumbs = thumbs
        self._rows_by_poster = {}
        thumbs.updated.connect(self._thumb_ready)

    def set_items(self, items):
        self.beginResetModel()
        self.items = list(items)
        self._rows_by_poster = {}
        for i, c in enumerate(self.items):
            if c.poster:
                self._rows_by_poster.setdefault(c.poster, []).append(i)
        self.endResetModel()

    def rowCount(self, parent=QModelIndex()):
        return 0 if parent.isValid() else len(self.items)

    def data(self, index, role=Qt.DisplayRole):
        if not index.isValid() or index.row() >= len(self.items):
            return None
        c = self.items[index.row()]
        if role == ClipRole:
            return c
        if role == Qt.DisplayRole:
            return c.name
        return None

    def clip(self, row):
        return self.items[row] if 0 <= row < len(self.items) else None

    def row_of(self, path):
        for i, c in enumerate(self.items):
            if c.path == path:
                return i
        return -1

    def _thumb_ready(self, src):
        for r in self._rows_by_poster.get(src, []):
            ix = self.index(r)
            self.dataChanged.emit(ix, ix)

    def refresh_row(self, path):
        r = self.row_of(path)
        if r >= 0:
            ix = self.index(r)
            self.dataChanged.emit(ix, ix)


def _rounded(rect, r):
    p = QPainterPath()
    p.addRoundedRect(QRectF(rect), r, r)
    return p


class ClipDelegate(QStyledItemDelegate):
    def __init__(self, view, model):
        super().__init__(view)
        self.view = view
        self.model = model
        self.grid = True
        base = view.font()
        self.f_title = QFont(base)
        self.f_title.setPointSizeF(base.pointSizeF() + 1)
        self.f_title.setBold(True)
        self.f_sub = QFont(base)
        self.f_badge = QFont(base)
        self.f_badge.setBold(True)
        self.f_small = QFont(base)
        self.f_small.setPointSizeF(max(7.0, base.pointSizeF() - 1))

    def sizeHint(self, option, index):
        if self.grid:
            return self.view.gridSize() - QSize(2, 2)
        return QSize(self.view.viewport().width(), 72)

    # --------------------------------------------------------------
    def paint(self, p, option, index):
        c = index.data(ClipRole)
        if c is None:
            return
        p.save()
        p.setRenderHint(QPainter.Antialiasing)
        p.setRenderHint(QPainter.SmoothPixmapTransform)
        selected = bool(option.state & QStyle.State_Selected)
        hover = bool(option.state & QStyle.State_MouseOver)
        if self.grid:
            self._paint_card(p, option.rect, c, selected, hover)
        else:
            self._paint_row(p, option.rect, c, selected, hover)
        p.restore()

    def _poster(self, p, rect, c, radius):
        path = _rounded(rect, radius)
        p.save()
        p.setClipPath(path)
        p.fillRect(rect, C_POSTER)
        pm = self.model.thumbs.get(c.poster)
        if pm is not None:
            src = pm.rect()
            # 填满（裁切中间）
            tr = rect.width() / rect.height()
            sr = src.width() / max(1, src.height())
            if sr > tr:
                w = int(src.height() * tr)
                src = QRect((src.width() - w) // 2, 0, w, src.height())
            else:
                h = int(src.width() / tr)
                src = QRect(0, (src.height() - h) // 2, src.width(), h)
            p.drawPixmap(rect, pm, src)
        else:
            p.setPen(C_SUB)
            p.setFont(self.f_sub)
            p.drawText(rect, Qt.AlignCenter, '加载中…' if c.poster else '无封面')
        p.restore()

    def _pill(self, p, x, y, text, bg, fg=QColor('#ffffff'), font=None, h=20):
        f = font or self.f_badge
        fm = QFontMetrics(f)
        w = fm.horizontalAdvance(text) + 14
        r = QRect(x, y, w, h)
        p.setPen(Qt.NoPen)
        p.setBrush(bg)
        p.drawRoundedRect(r, h / 2, h / 2)
        p.setPen(fg)
        p.setFont(f)
        p.drawText(r, Qt.AlignCenter, text)
        return w

    def _paint_card(self, p, rect, c, selected, hover):
        r = rect.adjusted(6, 6, -6, -6)
        p.setPen(Qt.NoPen)
        p.setBrush(C_BG_HOVER if hover or selected else C_BG)
        p.drawRoundedRect(r, 8, 8)
        poster_h = int(r.width() * 9 / 16)
        pr = QRect(r.x(), r.y(), r.width(), poster_h)
        self._poster(p, pr, c, 8)

        # 几杀角标
        kc = badge_color(c)
        self._pill(p, pr.x() + 8, pr.y() + 8, badge_text(c), kc,
                   QColor('#1a1200') if c.kills == 5 else QColor('#ffffff'))
        # 收藏
        if c.path in self.model.favs:
            p.setPen(QColor('#f5c451'))
            p.setFont(self.f_title)
            p.drawText(QRect(pr.right() - 30, pr.y() + 4, 26, 24), Qt.AlignCenter, '★')
        # 时长
        dur = data.fmt_dur(c.duration_s)
        w = 0
        if dur:
            fm = QFontMetrics(self.f_small)
            w = fm.horizontalAdvance(dur) + 12
            self._pill(p, pr.right() - w - 6, pr.bottom() - 26, dur, QColor(0, 0, 0, 170),
                       font=self.f_small, h=20)
        # 已上传云空间
        if getattr(c, 'uploaded', False):
            fm = QFontMetrics(self.f_small)
            uw = fm.horizontalAdvance('已上云') + 12
            self._pill(p, pr.right() - w - uw - 12, pr.bottom() - 26, '已上云', QColor(30, 120, 200, 200),
                       font=self.f_small, h=20)

        # 文字区
        tx = r.x() + 10
        tw = r.width() - 20
        y = pr.bottom() + 8
        fm = QFontMetrics(self.f_title)
        title = ' · '.join(b for b in (c.agent, c.map) if b) or c.name
        res_w = 0
        if c.won is not None:
            txt = ('胜 ' if c.won else '负 ') + c.score
            res_w = QFontMetrics(self.f_small).horizontalAdvance(txt) + 14
            self._pill(p, r.right() - 10 - res_w, y + 1, txt,
                               QColor(61, 220, 151, 40) if c.won else QColor(255, 107, 107, 40),
                               C_WIN if c.won else C_LOSE, self.f_small, 20)
        p.setFont(self.f_title)
        p.setPen(C_TEXT)
        p.drawText(QRect(tx, y, tw - res_w - 6, fm.height() + 2), Qt.AlignLeft | Qt.AlignVCenter,
                   fm.elidedText(title, Qt.ElideRight, tw - res_w - 6))
        y += fm.height() + 6
        p.setFont(self.f_sub)
        p.setPen(C_SUB)
        bits = [c.date_str]
        if c.kda:
            bits.append('KDA ' + c.kda)
        sub = '   '.join(b for b in bits if b)
        fm2 = QFontMetrics(self.f_sub)
        if fm2.horizontalAdvance(sub) > tw and len(bits) > 1:
            sub = '  '.join(b for b in bits if b)     # 卡片很窄时压紧间距
        p.drawText(QRect(tx, y, tw, fm2.height() + 2), Qt.AlignLeft | Qt.AlignVCenter,
                   fm2.elidedText(sub, Qt.ElideRight, tw))

        if selected:
            p.setPen(QPen(C_RED, 2))
            p.setBrush(Qt.NoBrush)
            p.drawRoundedRect(QRectF(r).adjusted(1, 1, -1, -1), 8, 8)

    def _paint_row(self, p, rect, c, selected, hover):
        r = rect.adjusted(6, 3, -6, -3)
        p.setPen(Qt.NoPen)
        p.setBrush(C_BG_HOVER if hover or selected else C_BG)
        p.drawRoundedRect(r, 6, 6)
        ph = r.height() - 10
        pr = QRect(r.x() + 5, r.y() + 5, int(ph * 16 / 9), ph)
        self._poster(p, pr, c, 4)
        x = pr.right() + 12
        res_txt = ('胜 ' if c.won else '负 ') + c.score if c.won is not None else c.score
        res_col = C_WIN if c.won else (C_LOSE if c.won is False else C_SUB)
        cols = [
            (c.agent, 70, C_TEXT, self.f_title),
            (c.map, 86, C_TEXT, self.f_sub),
            (res_txt, 70, res_col, self.f_sub),
            (c.date_str, 128, C_SUB, self.f_sub),
            ('KDA ' + c.kda if c.kda else '', 106, C_SUB, self.f_sub),
            (data.fmt_dur(c.duration_s), 50, C_SUB, self.f_sub),
            (c.mode, 80, C_SUB, self.f_sub),
        ]
        kc = badge_color(c)
        fg = QColor('#1a1200') if c.kills == 5 else QColor('#fff')
        need = 86 + sum(w for _, w, _, _ in cols) + 34
        if x + need <= r.right():
            # 宽：一行排开
            cy = r.y() + (r.height() - 22) // 2
            bw = self._pill(p, x, cy, badge_text(c), kc, fg, h=22)
            x += max(bw, 76) + 10
            for text, w, col, f in cols:
                p.setFont(f)
                p.setPen(col)
                fm = QFontMetrics(f)
                p.drawText(QRect(x, r.y(), w, r.height()), Qt.AlignLeft | Qt.AlignVCenter,
                           fm.elidedText(text or '', Qt.ElideRight, w - 6))
                x += w
        else:
            # 窄：两行，信息一个不少
            right = r.right() - 34
            mid = r.y() + r.height() // 2
            bw = self._pill(p, x, mid - 24, badge_text(c), kc, fg, font=self.f_small, h=20)
            x1 = x + bw + 8
            fmt = QFontMetrics(self.f_title)
            fms = QFontMetrics(self.f_sub)
            rw = fms.horizontalAdvance(res_txt) + 4 if res_txt else 0
            title = ' · '.join(b for b in (c.agent, c.map) if b) or c.name
            p.setFont(self.f_title)
            p.setPen(C_TEXT)
            p.drawText(QRect(x1, mid - 26, max(0, right - x1 - rw - 8), 24), Qt.AlignLeft | Qt.AlignVCenter,
                       fmt.elidedText(title, Qt.ElideRight, max(0, right - x1 - rw - 8)))
            if res_txt:
                p.setFont(self.f_sub)
                p.setPen(res_col)
                p.drawText(QRect(right - rw, mid - 26, rw, 24), Qt.AlignRight | Qt.AlignVCenter, res_txt)
            right2 = r.right() - (34 if c.path in self.model.favs else 8)
            parts = [c.date_str, 'KDA ' + c.kda if c.kda else '', data.fmt_dur(c.duration_s), c.mode]
            line2 = ' · '.join(b for b in parts if b)
            if fms.horizontalAdvance(line2) > right2 - x:
                parts[1] = c.kda          # 太窄就去掉「KDA」字样
                line2 = ' · '.join(b for b in parts if b)
            p.setFont(self.f_sub)
            p.setPen(C_SUB)
            p.drawText(QRect(x, mid + 2, max(0, right2 - x), 24), Qt.AlignLeft | Qt.AlignVCenter,
                       fms.elidedText(line2, Qt.ElideRight, max(0, right2 - x)))
        if c.path in self.model.favs:
            p.setPen(QColor('#f5c451'))
            p.setFont(self.f_title)
            p.drawText(QRect(r.right() - 30, r.y(), 26, r.height()), Qt.AlignCenter, '★')
        if selected:
            p.setPen(QPen(C_RED, 2))
            p.setBrush(Qt.NoBrush)
            p.drawRoundedRect(QRectF(r).adjusted(1, 1, -1, -1), 6, 6)


class ClipView(QListView):
    """卡片墙 / 列表两种显示，卡片宽度随窗口自动铺满。"""
    activatedClip = Signal(object)

    MIN_CARD = 270

    def __init__(self, thumbs, parent=None):
        super().__init__(parent)
        self.model_ = ClipModel(thumbs, self)
        self.setModel(self.model_)
        self.delegate = ClipDelegate(self, self.model_)
        self.setItemDelegate(self.delegate)
        self.setMouseTracking(True)
        self.setSelectionMode(QAbstractItemView.SingleSelection)
        self.setVerticalScrollMode(QAbstractItemView.ScrollPerPixel)
        self.verticalScrollBar().setSingleStep(24)
        self.setUniformItemSizes(True)
        self.setSpacing(0)
        self.setFrameShape(QListView.NoFrame)
        self.set_grid(True)

    def set_grid(self, on):
        self.delegate.grid = on
        if on:
            self.setViewMode(QListView.IconMode)
            self.setFlow(QListView.LeftToRight)
            self.setWrapping(True)
            self.setMovement(QListView.Static)
        else:
            self.setViewMode(QListView.ListMode)
            self.setFlow(QListView.TopToBottom)
            self.setWrapping(False)
            self.setGridSize(QSize())
        # 不用 Qt 自带的 Adjust（它会延迟重排，拖动时先画一帧空白 → 闪烁），尺寸自己同步算
        self.setResizeMode(QListView.Fixed)
        self._relayout(force=True)

    def _grid_for(self, vw):
        # 始终给滚动条留位置，避免滚动条出现/消失时列数来回跳
        avail = vw - 6 - (0 if self.verticalScrollBar().isVisible() else self.verticalScrollBar().sizeHint().width())
        cols = max(1, avail // self.MIN_CARD)
        w = max(160, avail // cols)
        fm = QFontMetrics(self.font())
        h = int((w - 12) * 9 / 16) + 12 + fm.height() * 2 + 30
        return QSize(w, h)

    def _relayout(self, force=False, vw=None):
        vw = vw if vw is not None else self.viewport().width()
        if self.delegate.grid:
            size = self._grid_for(vw)
            if size != self.gridSize():
                self.setGridSize(size)
                force = True
        if force:
            self.doItemsLayout()       # 立即重排，不留空白帧
            self.viewport().update()

    def resizeEvent(self, e):
        super().resizeEvent(e)
        self._relayout(force=not self.delegate.grid)

    def current_clip(self):
        ix = self.currentIndex()
        return self.model_.clip(ix.row()) if ix.isValid() else None

    def select_path(self, path):
        r = self.model_.row_of(path)
        if r >= 0:
            ix = self.model_.index(r)
            self.setCurrentIndex(ix)
            self.scrollTo(ix)
            return True
        return False
