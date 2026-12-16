# -*- coding: utf-8 -*-
"""日志：写到安装目录下的 logs\\YYYY-MM-DD.log（一天一个文件），保留 30 天。
安装目录写不进去时退到 %LOCALAPPDATA%\\ValMomentsManager\\logs。"""
import datetime
import logging
import os
import sys
import time
import traceback

KEEP_DAYS = 30
_dir = None
log = logging.getLogger('valmoments')


def _app_dir():
    if getattr(sys, 'frozen', False):
        return os.path.dirname(sys.executable)
    return os.path.dirname(os.path.dirname(os.path.abspath(__file__)))


def _writable(d):
    try:
        os.makedirs(d, exist_ok=True)
        t = os.path.join(d, '.w')
        with open(t, 'w') as f:
            f.write('1')
        os.remove(t)
        return True
    except Exception:
        return False


def log_dir():
    global _dir
    if _dir:
        return _dir
    d = os.path.join(_app_dir(), 'logs')
    if not _writable(d):
        base = os.environ.get('LOCALAPPDATA') or os.path.expanduser('~')
        d = os.path.join(base, 'ValMomentsManager', 'logs')
        os.makedirs(d, exist_ok=True)
    _dir = d
    return d


def today_file():
    return os.path.join(log_dir(), datetime.date.today().isoformat() + '.log')


class _DailyHandler(logging.Handler):
    """按日期写文件，跨过午夜自动换到新的一天。"""

    def __init__(self):
        super().__init__()
        self._day = None
        self._f = None
        self.setFormatter(logging.Formatter('%(asctime)s [%(levelname)s] %(message)s', '%H:%M:%S'))

    def emit(self, record):
        try:
            day = datetime.date.today().isoformat()
            if day != self._day or self._f is None:
                if self._f:
                    self._f.close()
                self._f = open(os.path.join(log_dir(), day + '.log'), 'a', encoding='utf-8')
                self._day = day
            self._f.write(self.format(record) + '\n')
            self._f.flush()
        except Exception:
            pass


def _cleanup():
    cut = time.time() - KEEP_DAYS * 86400
    try:
        for n in os.listdir(log_dir()):
            p = os.path.join(log_dir(), n)
            if n.endswith('.log') and os.path.getmtime(p) < cut:
                os.remove(p)
    except Exception:
        pass


def setup(version=''):
    if log.handlers:
        return
    log.setLevel(logging.INFO)
    log.addHandler(_DailyHandler())
    log.propagate = False
    _cleanup()

    def hook(t, v, tb):
        log.error('未处理的错误：\n%s', ''.join(traceback.format_exception(t, v, tb)))
        sys.__excepthook__(t, v, tb)
    sys.excepthook = hook
    try:
        from PySide6.QtCore import qInstallMessageHandler, QtMsgType

        def qt_handler(mode, ctx, msg):
            if mode in (QtMsgType.QtWarningMsg, QtMsgType.QtCriticalMsg, QtMsgType.QtFatalMsg):
                if 'propagateSizeHints' in msg:
                    return
                log.warning('Qt：%s', msg)
        qInstallMessageHandler(qt_handler)
    except Exception:
        pass
    import platform
    log.info('==== 启动 v%s  %s  Python %s ====', version, platform.platform(), platform.python_version())


def export_name():
    return 'ValMoments_日志_%s.log' % datetime.date.today().isoformat()


def export(dest):
    """把最近 7 天的日志按日期合并成一个文件。"""
    files = sorted(n for n in os.listdir(log_dir()) if n.endswith('.log'))[-7:]
    with open(dest, 'w', encoding='utf-8') as out:
        for n in files:
            out.write('######## %s ########\n' % n[:-4])
            with open(os.path.join(log_dir(), n), encoding='utf-8', errors='replace') as f:
                out.write(f.read())
            out.write('\n')
    return len(files)
