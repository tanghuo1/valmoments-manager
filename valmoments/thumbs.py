# -*- coding: utf-8 -*-
"""封面缩略图：后台线程加载、缩放并缓存到磁盘，界面线程只拿现成的小图，不会卡。"""
import hashlib
import os

from PySide6.QtCore import QObject, QRunnable, QSize, Qt, QThreadPool, Signal
from PySide6.QtGui import QImage, QImageReader, QPixmap

THUMB_W, THUMB_H = 400, 225
CACHE_DIR = os.path.join(os.environ.get('LOCALAPPDATA') or os.path.expanduser('~'),
                         'ValMomentsManager', 'thumbs')


def _cache_path(src):
    try:
        mt = os.path.getmtime(src)
    except OSError:
        mt = 0
    h = hashlib.md5(('%s|%s' % (os.path.normcase(src), mt)).encode('utf-8')).hexdigest()
    return os.path.join(CACHE_DIR, h + '.jpg')


class _Signals(QObject):
    ready = Signal(str, QImage)


class _Job(QRunnable):
    def __init__(self, src, sig):
        super().__init__()
        self.src, self.sig = src, sig
        self.setAutoDelete(True)

    def run(self):
        img = QImage()
        cp = _cache_path(self.src)
        if os.path.isfile(cp):
            img.load(cp)
        if img.isNull():
            r = QImageReader(self.src)
            r.setAutoTransform(True)
            sz = r.size()
            if sz.isValid() and sz.width() > THUMB_W * 2:
                # 解码时直接缩小，大图也很快
                r.setScaledSize(sz.scaled(QSize(THUMB_W * 2, THUMB_H * 2), Qt.KeepAspectRatio))
            img = r.read()
            if not img.isNull():
                img = img.scaled(THUMB_W, THUMB_H, Qt.KeepAspectRatioByExpanding, Qt.SmoothTransformation)
                x = max(0, (img.width() - THUMB_W) // 2)
                y = max(0, (img.height() - THUMB_H) // 2)
                img = img.copy(x, y, THUMB_W, THUMB_H)
                try:
                    os.makedirs(CACHE_DIR, exist_ok=True)
                    img.save(cp, 'JPG', 85)
                except Exception:
                    pass
        self.sig.ready.emit(self.src, img)


class ThumbCache(QObject):
    """get(src) 立即返回已加载的 QPixmap 或 None；没加载过的会在后台加载，完成后发 updated。"""
    updated = Signal(str)

    def __init__(self, parent=None):
        super().__init__(parent)
        self._pix = {}
        self._pending = set()
        self._failed = set()
        self._pool = QThreadPool(self)
        self._pool.setMaxThreadCount(max(2, min(6, (os.cpu_count() or 4) - 1)))
        self._sig = _Signals()
        self._sig.ready.connect(self._done)

    def get(self, src):
        if not src:
            return None
        p = self._pix.get(src)
        if p is not None:
            return p
        if src not in self._pending and src not in self._failed:
            self._pending.add(src)
            self._pool.start(_Job(src, self._sig))
        return None

    def _done(self, src, img):
        self._pending.discard(src)
        if img.isNull():
            self._failed.add(src)
            return
        self._pix[src] = QPixmap.fromImage(img)
        self.updated.emit(src)
