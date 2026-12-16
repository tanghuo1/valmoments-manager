# -*- coding: utf-8 -*-
"""视频墙：虚拟化的列表模型 + 自绘卡片 / 列表行。几千个视频也只画看得见的那几个。"""
from PySide6.QtCore import QAbstractListModel, QModelIndex, QPointF, QRect, QRectF, QSize, Qt, Signal
from PySide6.QtGui import QColor, QFont, QFontMetrics, QPainter, QPainterPath, QPen, QPolygonF
from PySide6.QtWidgets import QAbstractItemView, QListView, QStyle, QStyledItemDelegate

try:
    from . import data
except ImportError:
    import data

ClipRole = Qt.UserRole + 1

C_BG = QColor('#2b2b2b')
C_BG_HOVER = QColor('#303030')
C_BORDER = QColor('#383838')
C_POSTER = QColor('#1f1f1f')
C_TEXT = QColor('#f2f2f2')
C_SUB = QColor('#a8a8a8')
C_DIM = QColor('#9a9a9a')
C_RED = QColor('#ff4655')
C_WIN = QColor('#4cc38a')
C_LOSE = QColor('#f27d8a')
# 弱玻璃（只用在压着封面的控件上）：深色雾面 + 细边 + 顶部高光
GLASS_DARK = QColor(26, 28, 32, 118)
GLASS_EDGE = QColor(255, 255, 255, 38)
GLASS_HI = QColor(255, 255, 255, 56)
KILL_COLORS = {5: QColor('#f5c451'), 4: QColor('#ff4655'), 3: QColor('#33b5e5')}
TYPE_COLORS = {'kill': QColor('#5a5f66'), 'death': QColor('#4e4a5c'), 'other': QColor('#505050')}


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

    def _pill(self, p, x, y, text, bg, fg=QColor('#ffffff'), font=None, h=20, glass=False, radius=6):
        """标签。glass=True 时是压在封面上的弱玻璃：半透明底 + 细边 + 顶部一条高光。"""
        f = font or self.f_badge
        fm = QFontMetrics(f)
        w = fm.horizontalAdvance(text) + 14
        r = QRectF(x + 0.5, y + 0.5, w - 1, h - 1)
        if glass:
            g = QColor(bg)
            if g.alpha() == 255:
                g.setAlpha(160)
            p.setPen(QPen(GLASS_EDGE, 1))
            p.setBrush(g)
            p.drawRoundedRect(r, radius, radius)
            p.setPen(QPen(GLASS_HI, 1))
            p.drawLine(QPointF(r.left() + radius, r.top() + 1), QPointF(r.right() - radius, r.top() + 1))
        else:
            p.setPen(Qt.NoPen)
            p.setBrush(bg)
            p.drawRoundedRect(r, radius, radius)
        p.setPen(fg)
        p.setFont(f)
        p.drawText(QRect(x, y, w, h), Qt.AlignCenter, text)
        return w

    def _play_button(self, p, pr):
        c = QPointF(pr.center())
        rad = max(16.0, min(24.0, pr.height() * 0.16))
        circle = QRectF(c.x() - rad, c.y() - rad, 2 * rad, 2 * rad)
        p.setPen(QPen(GLASS_EDGE, 1))
        p.setBrush(GLASS_DARK)
        p.drawEllipse(circle)
        p.setPen(QPen(GLASS_HI, 1))
        p.setBrush(Qt.NoBrush)
        p.drawArc(circle.adjusted(1, 1, -1, -1), 40 * 16, 100 * 16)
        k = rad / 24.0
        p.setPen(Qt.NoPen)
        p.setBrush(QColor('#ffffff'))
        p.drawPolygon(QPolygonF([QPointF(c.x() - 6 * k + 1, c.y() - 8 * k), QPointF(c.x() - 6 * k + 1, c.y() + 8 * k),
                                 QPointF(c.x() + 8 * k + 1, c.y())]))

    def _star(self, p, cx, cy, size, color):
        """线条五角星（收藏）。"""
        import math
        pts = []
        for i in range(10):
            ang = -math.pi / 2 + i * math.pi / 5
            rr = size / 2 if i % 2 == 0 else size / 4.6
            pts.append(QPointF(cx + rr * math.cos(ang), cy + rr * math.sin(ang)))
        p.setPen(QPen(color, 1.4, Qt.SolidLine, Qt.RoundCap, Qt.RoundJoin))
        p.setBrush(QColor(color.red(), color.green(), color.blue(), 70))
        p.drawPolygon(QPolygonF(pts))

    def _paint_card(self, p, rect, c, selected, hover):
        """卡片：16:9 封面（左下徽章 / 右上时长 / 右下收藏星 / 悬停播放钮），
        下面三行：标题（英雄 几杀 · 地图）、模式 · 胜负 · KDA、日期。"""
        r = rect.adjusted(6, 6, -6, -6)
        p.setPen(QPen(C_BORDER, 1))
        p.setBrush(C_BG_HOVER if hover or selected else C_BG)
        p.drawRoundedRect(QRectF(r).adjusted(0.5, 0.5, -0.5, -0.5), 8, 8)
        ip = 6
        poster_h = int((r.width() - 2 * ip) * 9 / 16)
        pr = QRect(r.x() + ip, r.y() + ip, r.width() - 2 * ip, poster_h)
        self._poster(p, pr, c, 5)
        if hover:
            self._play_button(p, pr)

        # ① 徽章：左下，弱玻璃，颜色按几杀
        self._pill(p, pr.x() + 8, pr.bottom() - 31, badge_text(c), badge_color(c), QColor('#ffffff'),
                   h=24, glass=True)
        # ② 时长：右上，弱玻璃；「已上云」挨在它左边
        dur = data.fmt_dur(c.duration_s)
        x_right = pr.right() - 8
        if dur:
            fm = QFontMetrics(self.f_small)
            w = fm.horizontalAdvance(dur) + 14
            self._pill(p, x_right - w, pr.y() + 8, dur, GLASS_DARK, font=self.f_small, h=22, glass=True)
            x_right -= w + 6
        if getattr(c, 'uploaded', False):
            fm = QFontMetrics(self.f_small)
            uw = fm.horizontalAdvance('已上云') + 14
            self._pill(p, x_right - uw, pr.y() + 8, '已上云', QColor(40, 120, 190, 150),
                       font=self.f_small, h=22, glass=True)
        # ③ 收藏星：右下，金色
        if c.path in self.model.favs:
            self._star(p, pr.right() - 18, pr.bottom() - 19, 18, QColor('#f5c451'))

        # ④ 标题一行，超长省略
        tx = r.x() + ip + 4
        tw = r.width() - 2 * (ip + 4)
        y = pr.bottom() + 8
        fmt = QFontMetrics(self.f_title)
        kind = badge_text(c)
        head = ' '.join(b for b in (c.agent, kind) if b)
        title = ' · '.join(b for b in (head, c.map) if b) or c.name
        p.setFont(self.f_title)
        p.setPen(C_TEXT)
        p.drawText(QRect(tx, y, tw, fmt.height() + 2), Qt.AlignLeft | Qt.AlignVCenter,
                   fmt.elidedText(title, Qt.ElideRight, tw))
        y += fmt.height() + 5

        # ⑤ 元信息：模式 · 胜负 比分 · KDA（胜负带颜色），下一行日期
        fms = QFontMetrics(self.f_sub)
        parts = []
        if c.mode:
            parts.append((c.mode, C_SUB))
        if c.won is not None:
            parts.append((('胜利 ' if c.won else '失败 ') + (c.score or ''), C_WIN if c.won else C_LOSE))
        elif c.score:
            parts.append((c.score, C_SUB))
        if c.kda:
            parts.append(('KDA ' + c.kda.replace('/', ' / '), C_SUB))
        p.setFont(self.f_sub)
        x = tx
        sep = '·'
        sep_w = fms.horizontalAdvance(sep) + 12
        for i, (t, col) in enumerate(parts):
            if i:
                if x + sep_w >= tx + tw:
                    break
                p.setPen(C_SUB)
                p.drawText(QRect(x + 2, y, sep_w, fms.height() + 2), Qt.AlignCenter, sep)
                x += 2
                x += sep_w
            room = tx + tw - x
            if room <= 8:
                break
            txt = fms.elidedText(t, Qt.ElideRight, room)
            p.setPen(col)
            p.drawText(QRect(x, y, room, fms.height() + 2), Qt.AlignLeft | Qt.AlignVCenter, txt)
            x += fms.horizontalAdvance(txt)
        y += fms.height() + 4
        p.setPen(C_DIM)
        p.drawText(QRect(tx, y, tw, fms.height() + 2), Qt.AlignLeft | Qt.AlignVCenter,
                   fms.elidedText(c.date_str or '', Qt.ElideRight, tw))

        # ⑥ 选中：1px 红框
        if selected:
            p.setPen(QPen(C_RED, 1))
            p.setBrush(Qt.NoBrush)
            p.drawRoundedRect(QRectF(r).adjusted(0.5, 0.5, -0.5, -0.5), 8, 8)

    def _paint_row(self, p, rect, c, selected, hover):
        r = rect.adjusted(6, 3, -6, -3)
        p.setPen(QPen(C_BORDER, 1))
        p.setBrush(C_BG_HOVER if hover or selected else C_BG)
        p.drawRoundedRect(QRectF(r).adjusted(0.5, 0.5, -0.5, -0.5), 6, 6)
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
        fg = QColor('#ffffff')
        need = 86 + sum(w for _, w, _, _ in cols) + 34
        if x + need <= r.right():
            # 宽：一行排开
            cy = r.y() + (r.height() - 22) // 2
            bw = self._pill(p, x, cy, badge_text(c), kc, fg, h=22, glass=True)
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
            bw = self._pill(p, x, mid - 24, badge_text(c), kc, fg, font=self.f_small, h=20, glass=True)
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
            self._star(p, r.right() - 17, r.center().y(), 16, QColor('#f5c451'))
        if selected:
            p.setPen(QPen(C_RED, 1))
            p.setBrush(Qt.NoBrush)
            p.drawRoundedRect(QRectF(r).adjusted(0.5, 0.5, -0.5, -0.5), 6, 6)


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
        h = int((w - 24) * 9 / 16) + 18 + fm.height() * 3 + 34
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
