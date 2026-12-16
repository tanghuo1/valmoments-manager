# -*- coding: utf-8 -*-
"""视频墙：虚拟化的列表模型 + 自绘卡片 / 列表行。几千个视频也只画看得见的那几个。"""
import os

from PySide6.QtCore import (QAbstractListModel, QEasingCurve, QModelIndex, QPoint, QPointF, QRect, QRectF, QSize, Qt,
                            QTimer, QVariantAnimation, Signal)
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
        self.shared = set()       # 已生成下载链接的视频（normcase 路径）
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


def _mix(a, b, t):
    return QColor(int(a.red() + (b.red() - a.red()) * t), int(a.green() + (b.green() - a.green()) * t),
                  int(a.blue() + (b.blue() - a.blue()) * t))


def _lerp_rect(a, b, t):
    return QRect(round(a.x() + (b.x() - a.x()) * t), round(a.y() + (b.y() - a.y()) * t),
                 round(a.width() + (b.width() - a.width()) * t), round(a.height() + (b.height() - a.height()) * t))


def _frame(p, r, radius, selected, h):
    """红框：指针指着时淡入（确认感），选中时更实一点。"""
    if selected:
        p.setPen(QPen(C_RED, 1.6))
    elif h > 0.01:
        col = QColor(C_RED)
        col.setAlpha(int(210 * h))
        p.setPen(QPen(col, 1.2))
    else:
        return
    p.setBrush(Qt.NoBrush)
    p.drawRoundedRect(QRectF(r).adjusted(0.8, 0.8, -0.8, -0.8), radius, radius)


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
        if self.view.pick_mode:
            selected = c.path in self.view.picked
        else:
            selected = bool(option.state & QStyle.State_Selected)
        hover = self.view.hover_level(index.row())
        rect, op = self.view.anim_rect(index.row(), option.rect)
        if op < 1.0:
            p.setOpacity(op)
        if self.grid:
            self._paint_card(p, rect, c, selected, hover)
        else:
            fade = self.view.row_fade()
            if fade is None:
                self._paint_row(p, rect, c, selected, hover, wide=self.view._row_wide)
            else:
                old_wide, t = fade
                p.setOpacity(op * (1 - t))
                self._paint_row(p, rect, c, selected, hover, wide=old_wide)
                p.setOpacity(op * t)
                self._paint_row(p, rect, c, selected, hover, wide=not old_wide)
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

    def _pick_or_shared(self, p, x, y, c, h):
        """多选时左上角画勾选框；平时，已生成过下载链接的画一个「已分享」。"""
        if self.view.pick_mode:
            on = c.path in self.view.picked
            r = QRectF(x + 0.5, y + 0.5, h - 1, h - 1)
            p.setPen(QPen(QColor(255, 255, 255, 200) if not on else C_RED, 1.4))
            p.setBrush(C_RED if on else GLASS_DARK)
            p.drawRoundedRect(r, 5, 5)
            if on:
                k = h / 22.0
                p.setPen(QPen(QColor('#ffffff'), 2.0 * k, Qt.SolidLine, Qt.RoundCap, Qt.RoundJoin))
                p.drawPolyline(QPolygonF([QPointF(x + 6 * k, y + 11.5 * k), QPointF(x + 9.5 * k, y + 15 * k),
                                          QPointF(x + 16 * k, y + 7.5 * k)]))
        elif os.path.normcase(c.path) in self.model.shared and h >= 20:
            self._pill(p, x, y, '已分享', QColor(60, 150, 100, 160), font=self.f_small, h=h, glass=True)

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

    def _paint_card(self, p, rect, c, selected, hover):  # noqa: C901
        """卡片：16:9 封面（左下徽章 / 右上时长 / 右下收藏星 / 悬停播放钮），
        下面三行：标题（英雄 几杀 · 地图）、模式 · 胜负 · KDA、日期。"""
        r = rect.adjusted(6, 6, -6, -6)
        p.setPen(QPen(C_BORDER, 1))
        p.setBrush(_mix(C_BG, C_BG_HOVER, 1.0 if selected else hover))
        p.drawRoundedRect(QRectF(r).adjusted(0.5, 0.5, -0.5, -0.5), 8, 8)
        ip = 6
        poster_h = int((r.width() - 2 * ip) * 9 / 16)
        pr = QRect(r.x() + ip, r.y() + ip, r.width() - 2 * ip, poster_h)
        self._poster(p, pr, c, 5)
        if hover > 0.01:
            o = p.opacity()
            p.setOpacity(o * hover)
            self._play_button(p, pr)
            p.setOpacity(o)

        self._pick_or_shared(p, pr.x() + 8, pr.y() + 8, c, 22)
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
        self._meta(p, tx, y, tw, parts)
        y += fms.height() + 4
        p.setPen(C_DIM)
        p.drawText(QRect(tx, y, tw, fms.height() + 2), Qt.AlignLeft | Qt.AlignVCenter,
                   fms.elidedText(c.date_str or '', Qt.ElideRight, tw))

        # ⑥ 红框：指着淡入，选中常亮
        _frame(p, r, 8, selected, hover)

    def row_is_wide(self, width):
        # v0.12 起列表行只有一种排版（宽窄都一样，只是省略多少），不再切换
        return True

    def _meta(self, p, x, y, w, parts):
        """一行元信息：各段用居中的「·」隔开，放不下就从后往前省略。"""
        fms = QFontMetrics(self.f_sub)
        p.setFont(self.f_sub)
        sep_w = fms.horizontalAdvance('·') + 12
        end = x + w
        first = True
        for t, col in parts:
            if not t:
                continue
            if x > end - 8:
                break
            if not first:
                p.setPen(C_SUB)
                p.drawText(QRect(x, y, sep_w, fms.height() + 2), Qt.AlignCenter, '·')
                x += sep_w
            room = end - x
            if room <= 8:
                break
            txt = fms.elidedText(t, Qt.ElideRight, room)
            p.setPen(col)
            box = QRect(x, y, room, fms.height() + 2)
            p.drawText(box, Qt.AlignLeft | Qt.AlignVCenter, txt)
            # 用实际排版宽度往后推（中文字体回退时 horizontalAdvance 会不准，间距忽大忽小）
            x += p.boundingRect(box, Qt.AlignLeft | Qt.AlignVCenter, txt).width()
            first = False

    def _paint_row(self, p, rect, c, selected, hover, wide=None):
        """列表行：和卡片同一套文字——第一行 徽章 + 英雄 · 地图（右边胜负比分），
        第二行 模式 · KDA · 日期；时长压在封面右下角。宽窄只影响省略多少，排版不变。"""
        r = rect.adjusted(6, 3, -6, -3)
        p.setPen(QPen(C_BORDER, 1))
        p.setBrush(_mix(C_BG, C_BG_HOVER, 1.0 if selected else hover))
        p.drawRoundedRect(QRectF(r).adjusted(0.5, 0.5, -0.5, -0.5), 6, 6)
        ph = r.height() - 10
        pr = QRect(r.x() + 5, r.y() + 5, int(ph * 16 / 9), ph)
        self._poster(p, pr, c, 4)
        dur = data.fmt_dur(c.duration_s)
        if dur:
            fm = QFontMetrics(self.f_small)
            dw = fm.horizontalAdvance(dur) + 10
            self._pill(p, pr.right() - dw - 3, pr.bottom() - 19, dur, GLASS_DARK, font=self.f_small, h=17,
                       glass=True, radius=4)
        self._pick_or_shared(p, pr.x() + 4, pr.y() + 4, c, 18)

        x = pr.right() + 14
        fav = c.path in self.model.favs
        right = r.right() - (34 if fav else 12)
        mid = r.y() + r.height() // 2
        fmt = QFontMetrics(self.f_title)
        fms = QFontMetrics(self.f_sub)
        # 第一行
        bw = self._pill(p, x, mid - 25, badge_text(c), badge_color(c), QColor('#ffffff'), h=22, glass=True)
        x1 = x + bw + 10
        if c.won is not None:
            res_txt = ('胜利 ' if c.won else '失败 ') + (c.score or '')
            res_col = C_WIN if c.won else C_LOSE
        else:
            res_txt, res_col = (c.score or ''), C_SUB
        rw = fms.horizontalAdvance(res_txt) + 2 if res_txt else 0
        title = ' · '.join(b for b in (c.agent, c.map) if b) or c.name
        tw = max(0, right - x1 - rw - 12)
        p.setFont(self.f_title)
        p.setPen(C_TEXT)
        p.drawText(QRect(x1, mid - 26, tw, 24), Qt.AlignLeft | Qt.AlignVCenter, fmt.elidedText(title, Qt.ElideRight, tw))
        if res_txt and right - rw > x1 + 40:
            p.setFont(self.f_sub)
            p.setPen(res_col)
            p.drawText(QRect(right - rw, mid - 26, rw, 24), Qt.AlignRight | Qt.AlignVCenter, res_txt)
        # 第二行
        parts = [(c.mode, C_SUB), (('KDA ' + c.kda.replace('/', ' / ')) if c.kda else '', C_SUB),
                 (c.date_str or '', C_DIM)]
        self._meta(p, x, mid + 3, max(0, right - x), parts)
        if fav:
            self._star(p, r.right() - 18, r.center().y(), 16, QColor('#f5c451'))
        _frame(p, r, 6, selected, hover)


class ClipView(QListView):
    """卡片墙 / 列表两种显示，卡片宽度随窗口自动铺满。"""
    activatedClip = Signal(object)
    pickedChanged = Signal(int)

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
        # 指针悬停：每个条目一个 0~1 的亮度，16ms 一步渐变
        self._hover_row = -1
        self._hover = {}
        self._hover_timer = QTimer(self)
        self._hover_timer.setInterval(16)
        self._hover_timer.timeout.connect(self._hover_tick)
        # 重排动画：列数变了时，卡片从旧位置滑到新位置
        self._anim_from = {}
        self._anim_t = 1.0
        self._anim = QVariantAnimation(self)
        self._anim.setDuration(260)
        self._anim.setStartValue(0.0)
        self._anim.setEndValue(1.0)
        self._anim.setEasingCurve(QEasingCurve.OutCubic)
        self._anim.valueChanged.connect(self._anim_step)
        self._anim.finished.connect(self._anim_done)
        self._layout_key = None
        # 列表行一行/两行切换时交叉淡化
        self._row_wide = None
        self._fade_old = None
        self._fade_t = 1.0
        self._fade = QVariantAnimation(self)
        self._fade.setDuration(180)
        self._fade.setStartValue(0.0)
        self._fade.setEndValue(1.0)
        self._fade.setEasingCurve(QEasingCurve.InOutQuad)
        self._fade.valueChanged.connect(self._fade_step)
        self._fade.finished.connect(self._fade_done)
        self.model_.modelReset.connect(self._model_reset)
        # 多选（上传用）：点一下勾选 / 取消，不打开播放器
        self.pick_mode = False
        self.picked = set()
        self._pick_anchor = -1
        self.set_grid(True)

    def _model_reset(self):
        self._anim.stop()
        self._anim_done()
        self._hover.clear()
        self._hover_row = -1

    # ---------------------------------------------------------- 悬停渐变
    def hover_level(self, row):
        return self._hover.get(row, 0.0)

    def _set_hover_row(self, row):
        if row != self._hover_row:
            self._hover_row = row
            if row >= 0:
                self._hover.setdefault(row, 0.0)
            self._hover_timer.start()

    def _hover_tick(self):
        done = True
        for row in list(self._hover):
            target = 1.0 if row == self._hover_row else 0.0
            v = self._hover[row]
            step = 0.16 if target > v else 0.11      # 进快出慢
            nv = min(target, v + step) if target > v else max(target, v - step)
            if nv != target:
                done = False
            if nv <= 0.0 and target == 0.0:
                del self._hover[row]
            else:
                self._hover[row] = nv
            ix = self.model_.index(row)
            if ix.isValid():
                self.viewport().update(self.visualRect(ix).adjusted(-2, -2, 2, 2))
        if done:
            self._hover_timer.stop()

    def set_pick_mode(self, on):
        self.pick_mode = bool(on)
        if not on:
            self.picked.clear()
        self._pick_anchor = -1
        self.viewport().update()
        self.pickedChanged.emit(len(self.picked))

    def set_picked(self, paths):
        self.picked = set(paths)
        self.viewport().update()
        self.pickedChanged.emit(len(self.picked))

    def mousePressEvent(self, e):
        if not self.pick_mode or e.button() != Qt.LeftButton:
            return super().mousePressEvent(e)
        ix = self.indexAt(e.position().toPoint())
        if not ix.isValid():
            return
        row = ix.row()
        if (e.modifiers() & Qt.ShiftModifier) and self._pick_anchor >= 0:
            a, b = sorted((self._pick_anchor, row))
            for r in range(a, b + 1):
                self.picked.add(self.model_.clip(r).path)
        else:
            path = self.model_.clip(row).path
            if path in self.picked:
                self.picked.discard(path)
            else:
                self.picked.add(path)
            self._pick_anchor = row
        self.viewport().update()
        self.pickedChanged.emit(len(self.picked))

    def mouseDoubleClickEvent(self, e):
        if self.pick_mode:
            return self.mousePressEvent(e)
        return super().mouseDoubleClickEvent(e)

    def mouseMoveEvent(self, e):
        super().mouseMoveEvent(e)
        ix = self.indexAt(e.position().toPoint())
        self._set_hover_row(ix.row() if ix.isValid() else -1)

    def leaveEvent(self, e):
        super().leaveEvent(e)
        self._set_hover_row(-1)

    def wheelEvent(self, e):
        super().wheelEvent(e)
        ix = self.indexAt(self.viewport().mapFromGlobal(e.globalPosition().toPoint()))
        self._set_hover_row(ix.row() if ix.isValid() else -1)

    # ---------------------------------------------------------- 重排动画
    def anim_rect(self, row, target):
        """返回这一帧该画的位置和不透明度。"""
        if self._anim_t >= 1.0 or not self._anim_from:
            return target, 1.0
        t = self._anim_t
        old = self._anim_from.get(row)
        if old is None:          # 之前不在画面里的：原地淡入
            return target, t
        return _lerp_rect(old, target, t), 1.0

    def _visible_rects(self):
        out = {}
        vr = self.viewport().rect()
        top = self.indexAt(QPoint(8, 8))
        start = top.row() if top.isValid() else 0
        n = self.model_.rowCount()
        for row in range(max(0, start - 8), n):
            rr = self.visualRect(self.model_.index(row))
            if rr.top() > vr.bottom():
                break
            if rr.intersects(vr):
                cur, _ = self.anim_rect(row, rr)
                out[row] = cur
        return out

    def _anim_step(self, v):
        self._anim_t = float(v)
        self.viewport().update()

    def _anim_done(self):
        self._anim_t = 1.0
        self._anim_from = {}
        self.viewport().update()

    def row_fade(self):
        if self._fade_old is None or self._fade_t >= 1.0:
            return None
        return self._fade_old, self._fade_t

    def _fade_step(self, v):
        self._fade_t = float(v)
        self.viewport().update()

    def _fade_done(self):
        self._fade_t = 1.0
        self._fade_old = None
        self.viewport().update()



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
        self._anim.stop()
        self._anim_from = {}
        self._anim_t = 1.0
        self._layout_key = None
        self._row_wide = None
        self._relayout(force=True, animate=False)

    def _grid_for(self, vw):
        # 始终给滚动条留位置，避免滚动条出现/消失时列数来回跳
        avail = vw - 6 - (0 if self.verticalScrollBar().isVisible() else self.verticalScrollBar().sizeHint().width())
        cols = max(1, avail // self.MIN_CARD)
        w = max(160, avail // cols)
        fm = QFontMetrics(self.font())
        h = int((w - 24) * 9 / 16) + 18 + fm.height() * 3 + 34
        return QSize(w, h)

    def _cols_for(self, vw):
        avail = vw - 6 - (0 if self.verticalScrollBar().isVisible() else self.verticalScrollBar().sizeHint().width())
        return max(1, avail // self.MIN_CARD)

    def _relayout(self, force=False, vw=None, animate=True):
        vw = vw if vw is not None else self.viewport().width()
        if self.delegate.grid:
            size = self._grid_for(vw)
            key = ('grid', self._cols_for(vw))
            if size != self.gridSize():
                old = self._visible_rects() if (animate and self.isVisible() and key != self._layout_key
                                                and self._layout_key is not None
                                                and self._layout_key[0] == 'grid') else None
                self.setGridSize(size)
                self.doItemsLayout()       # 立即重排，不留空白帧
                force = False
                if old:
                    self._anim.stop()
                    self._anim_from = old
                    self._anim_t = 0.0
                    self._anim.start()
                self.viewport().update()
            self._layout_key = key
        else:
            self._layout_key = ('list',)
            wide = self.delegate.row_is_wide(vw)
            if animate and self._row_wide is not None and wide != self._row_wide and self.isVisible():
                self._fade.stop()
                self._fade_old = self._row_wide
                self._fade_t = 0.0
                self._fade.start()
            self._row_wide = wide
        if force:
            self.doItemsLayout()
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
