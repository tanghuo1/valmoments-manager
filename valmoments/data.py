# -*- coding: utf-8 -*-
"""
数据层：查找目录、解密「无畏时刻」数据库、扫描视频与对局回放。

国服登录器的「无畏时刻」：
  视频目录（默认）：  %USERPROFILE%\\AppData\\ACLOS\\aclos-highlight
  元数据（加密）：    %APPDATA%\\ACLOS\\WonderfulDb\\<openid>
                      %APPDATA%\\ACLOS\\WeGameWonderfulDb\\<gopenid>
  解密：key = sha256(openid).hex[:32], iv = [:16]，AES-CBC，磁盘上为 hex 文本
        WeGame 版 key = iv = [:16]
  解密规则参考 MIT 开源项目 717cc-chen/valorant-moments。

对局回放：%LOCALAPPDATA%\\VALORANT\\Saved\\Demos\\*.vrf（游戏数据，不是视频）
"""
import hashlib
import json
import os
import re
import time
from dataclasses import dataclass, field
from urllib.parse import unquote, urlparse

try:
    from . import mapping
except ImportError:  # 直接运行
    import mapping

try:
    from Crypto.Cipher import AES
except Exception:  # pragma: no cover
    AES = None

VIDEO_EXT = {'.mp4', '.mov', '.mkv', '.webm', '.m4v', '.flv', '.avi'}

# 几杀分类
KILL_LABELS = {3: '三杀', 4: '四杀', 5: '五杀'}

# 分类：五杀/四杀/三杀/击杀集锦/死亡集锦/其他
CATEGORIES = [('all', '全部'), ('fav', '收藏'), ('5', '五杀'), ('4', '四杀'), ('3', '三杀'),
              ('kill', '击杀集锦'), ('death', '死亡集锦'), ('other', '其他')]


@dataclass
class Clip:
    path: str
    name: str
    kills: int = 0            # 3/4/5，0 = 不是多杀或未识别
    type_name: str = ''       # 客户端给的原始类型，如「三杀时刻」「击杀集锦」
    source: str = ''          # 'db' 数据库 / 'name' 文件名 / 'scan' 未识别
    match_id: str = ''
    time_ms: int = 0
    duration_s: int = 0
    size: int = 0
    poster: str = ''
    agent: str = ''
    map: str = ''
    mode: str = ''
    kda: str = ''
    score: str = ''
    won: object = None
    resolution: str = ''
    uploaded: bool = False    # 无畏时刻记录里 is_upload（已上传到云空间）

    @property
    def category(self):
        if self.kills >= 3:
            return str(self.kills)
        t = self.type_name or ''
        if '击杀' in t:
            return 'kill'
        if '死亡' in t:
            return 'death'
        return 'other'

    @property
    def day_str(self):
        return time.strftime('%Y-%m-%d', time.localtime(self.time_ms / 1000)) if self.time_ms else ''

    @property
    def date_str(self):
        if not self.time_ms:
            return ''
        return time.strftime('%Y-%m-%d %H:%M', time.localtime(self.time_ms / 1000))


@dataclass
class Replay:
    path: str
    match_id: str
    time_ms: int
    size: int
    agent: str = ''
    map: str = ''
    multikills: list = field(default_factory=list)   # 同场无畏时刻里的多杀类型

    @property
    def date_str(self):
        return time.strftime('%Y-%m-%d %H:%M', time.localtime(self.time_ms / 1000)) if self.time_ms else ''


# ------------------------------------------------------------------ 路径

def _home():
    return os.path.expanduser('~')


def _appdata():
    return os.environ.get('APPDATA') or os.path.join(_home(), 'AppData', 'Roaming')


def _localappdata():
    return os.environ.get('LOCALAPPDATA') or os.path.join(_home(), 'AppData', 'Local')


def default_clip_dirs():
    """可能存放精彩瞬间的目录，存在的才返回。"""
    cands = [
        os.path.join(_home(), 'AppData', 'ACLOS', 'aclos-highlight'),
        os.path.join(_appdata(), 'ACLOS', 'aclos-highlight'),
        os.path.join(_localappdata(), 'ACLOS', 'aclos-highlight'),
        os.path.join(_home(), 'AppData', 'LocalLow', 'Riot Games', 'Valorant'),
        os.path.join(_home(), 'AppData', 'LocalLow', 'Riot Games', 'Valorant', 'Saved', 'Clips'),
    ]
    # 「视频」文件夹里和游戏有关的子目录（导出的视频常在这里）
    vids = os.path.join(_home(), 'Videos')
    try:
        for n in os.listdir(vids):
            low = n.lower()
            if any(k in low for k in ('valorant', '无畏', '瓦', 'highlight', 'aclos', '精彩')):
                cands.append(os.path.join(vids, n))
    except OSError:
        pass
    out = []
    for c in cands:
        if os.path.isdir(c) and c not in out:
            out.append(c)
    # 从数据库里读到的视频实际所在目录（用户改过保存路径时靠这个找到）
    for clip in _db_clips(force=True):
        d = _top_dir(clip.path)
        if d and os.path.isdir(d) and d not in out:
            out.append(d)
    return out


def _top_dir(path):
    """视频通常在 <根>/<对局>/<文件>，取根。"""
    d = os.path.dirname(path)
    parent = os.path.dirname(d)
    return parent if parent and parent != d else d


def default_replay_dirs():
    cands = [os.path.join(_localappdata(), 'VALORANT', 'Saved', 'Demos')]
    return [c for c in cands if os.path.isdir(c)]


def db_dirs():
    out = []
    for base in (os.path.join(_appdata(), 'ACLOS'), os.path.join(_localappdata(), 'ACLOS'),
                 os.path.join(_home(), 'AppData', 'ACLOS')):
        for sub, kind in (('WonderfulDb', 'full'), ('WeGameWonderfulDb', 'wegame')):
            p = os.path.join(base, sub)
            if os.path.isdir(p):
                out.append((p, kind))
    return out


# ------------------------------------------------------------------ 解密

def _derive(ident, n):
    return hashlib.sha256(ident.encode('utf-8')).hexdigest()[:n].encode('utf-8')


def decrypt_db_file(path, ident):
    if AES is None:
        raise RuntimeError('缺少 pycryptodome')
    with open(path, 'r', encoding='utf-8', errors='ignore') as f:
        raw = re.sub(r'[^0-9a-fA-F]', '', f.read())
    if len(raw) < 64:
        return None
    if len(raw) % 2:
        raw = raw[:-1]
    data = bytes.fromhex(raw)
    data = data[: len(data) - len(data) % 16]
    for key, iv in ((_derive(ident, 32), _derive(ident, 16)), (_derive(ident, 16), _derive(ident, 16))):
        try:
            dec = AES.new(key, AES.MODE_CBC, iv).decrypt(data)
            last = dec[-1]
            if 1 <= last <= 16 and dec[-last:] == bytes([last]) * last:
                dec = dec[:-last]
            else:
                dec = dec.rstrip(b'\x00')
            obj = json.loads(dec.decode('utf-8', 'ignore'))
            if isinstance(obj, dict):
                return obj
        except Exception:
            continue
    return None


def _to_path(src):
    if not src:
        return ''
    if src.lower().startswith('file:'):
        p = unquote(urlparse(src).path)
        if re.match(r'^/[A-Za-z]:', p):
            p = p[1:]
        elif urlparse(src).netloc and os.name == 'nt':
            p = '\\\\' + urlparse(src).netloc + p   # file://server/share
        if os.name != 'nt':
            p = '/' + p.lstrip('/')
        return os.path.normpath(p)
    return os.path.normpath(src)


def kills_from_type(t):
    t = (t or '').strip()
    if not t:
        return 0
    if '五杀' in t or '团灭' in t or 'ace' in t.lower() or '5k' in t.lower():
        return 5
    if '四杀' in t or '4k' in t.lower():
        return 4
    if '三杀' in t or '3k' in t.lower():
        return 3
    return 0


_NAME_PATTERNS = [
    (5, re.compile(r'(五杀|团灭|ace|5k|penta|quintuple)', re.I)),
    (4, re.compile(r'(四杀|4k|quadra)', re.I)),
    (3, re.compile(r'(三杀|3k|triple)', re.I)),
]


def kills_from_name(name):
    for k, pat in _NAME_PATTERNS:
        if pat.search(name):
            return k
    return 0


_db_cache = {'t': 0, 'clips': [], 'errors': [], 'dbs': []}


def _db_clips(force=False):
    if not force and time.time() - _db_cache['t'] < 30:
        return _db_cache['clips']
    matches, errors, dbs = {}, [], []
    for d, kind in db_dirs():
        try:
            names = os.listdir(d)
        except OSError:
            continue
        for name in names:
            p = os.path.join(d, name)
            if name.startswith('snapshot') or not os.path.isfile(p) or os.path.getsize(p) < 128:
                continue
            try:
                obj = decrypt_db_file(p, name)
            except Exception as e:
                errors.append('%s: %s' % (p, e))
                continue
            if not obj:
                errors.append('%s: 无法解密' % p)
                continue
            n_m, n_v, newest = 0, 0, 0
            for key, value in obj.items():
                if not key.startswith('key_wonderful_list_') or not isinstance(value, list):
                    continue
                for m in value:
                    if isinstance(m, dict):
                        _note_fields(m)
                        n_m += 1
                        n_v += len(m.get('videos') or [])
                        newest = max(newest, int(m.get('matches_time') or 0))
                        _merge(matches, m)
            dbs.append((p, n_m, n_v, newest))
    clips, seen = [], set()
    for m in matches.values():
        for c in _clips_from_match(m):
            k = os.path.normcase(c.path)
            if k not in seen:
                seen.add(k)
                clips.append(c)
    _db_cache.update(t=time.time(), clips=clips, errors=errors, dbs=dbs)
    return clips


_fields = {'match': set(), 'video': set(), 'urls': {}}


def _note_fields(m):
    """记下记录里出现过的字段和网络链接（看有没有云空间的线索）。"""
    _fields['match'].update(k for k in m.keys())
    for v in m.get('videos') or []:
        if not isinstance(v, dict):
            continue
        _fields['video'].update(v.keys())
        u = repr(v.get('is_upload'))
        _fields.setdefault('upload', {})
        _fields['upload'][u] = _fields['upload'].get(u, 0) + 1
        for k, val in v.items():
            if isinstance(val, str) and val.lower().startswith(('http://', 'https://')):
                host = urlparse(val).netloc
                key = '%s → %s' % (k, host)
                _fields['urls'][key] = _fields['urls'].get(key, 0) + 1


def _merge(store, m):
    """同一场对局可能在完整版库和 WeGame 库里各有一份：字段互补、视频取并集。"""
    mid = m.get('matches_id') or id(m)
    cur = store.get(mid)
    if cur is None:
        store[mid] = dict(m, videos=list(m.get('videos') or []))
        return
    have = {(v.get('video_src') or '') for v in cur['videos']}
    for v in m.get('videos') or []:
        if (v.get('video_src') or '') not in have:
            cur['videos'].append(v)
    for f in ('agent', 'map', 'stats', 'mode', 'matches_time'):
        if not cur.get(f) and m.get(f):
            cur[f] = m[f]


def _clips_from_match(m):
    out = []
    stats = m.get('stats') or {}
    ag = m.get('agent') or {}
    mp = m.get('map') or {}
    agent_en = ag.get('agent_name') or '' if isinstance(ag, dict) else str(ag)
    if isinstance(mp, dict):
        map_cn = mapping.map_cn(mp.get('map_id') or '', mp.get('map_name') or '')
    else:
        map_cn = mapping.map_cn(str(mp), '')
    mode_raw = stats.get('mode_name') or m.get('mode') or ''
    mode = mapping.mode_cn(mode_raw) or ('' if '/' in mode_raw else mode_raw)
    k, d, a = stats.get('kills'), stats.get('deaths'), stats.get('assists')
    kda = '%s/%s/%s' % (k, d, a if a is not None else 0) if k is not None and d is not None else ''
    rw, rl = stats.get('rounds_won'), stats.get('rounds_lost')
    score = '%s:%s' % (rw, rl) if rw is not None and rl is not None else ''
    won = stats.get('has_won') if isinstance(stats.get('has_won'), bool) else None
    for v in m.get('videos') or []:
        path = _to_path(v.get('video_src') or '')
        if not path:
            continue
        t = (v.get('video_type') or '').strip()
        dur = v.get('video_duration') or 0
        res = (v.get('video_resolution') or '').replace('\r', 'x').replace('\n', 'x')
        res = 'x'.join(p for p in re.split(r'[xX]', res) if p.strip())
        out.append(Clip(
            path=path,
            name=os.path.splitext(os.path.basename(path))[0],
            kills=kills_from_type(t) or kills_from_name(os.path.basename(path)),
            type_name=t,
            source='db',
            match_id=m.get('matches_id') or '',
            time_ms=m.get('matches_time') or v.get('video_time') or 0,
            duration_s=round(dur / 1000) if dur else 0,
            size=v.get('video_size') or 0,
            poster=_to_path(v.get('video_poster') or ''),
            agent=mapping.agent_cn(agent_en),
            map=map_cn,
            mode=mode,
            kda=kda,
            score=score,
            won=won,
            resolution=res,
            uploaded=_truthy(v.get('is_upload')),
        ))
    return out


def _truthy(x):
    if isinstance(x, str):
        return x.strip().lower() in ('1', 'true', 'yes')
    return bool(x)


def db_errors():
    return list(_db_cache['errors'])


# ------------------------------------------------------------------ 扫描

# 只跳过缓存/临时目录。剪辑导出（edit/export）和录制目录都要扫，导出的视频常放在那里。
SKIP_DIRS = {'videoexporttmp', 'snapshot', 'cover', 'temp', 'tmp', 'cache', 'thumb', 'thumbs', 'poster'}
EXPORT_HINTS = ('edit', 'export', '导出', '剪辑')

# 扫描报告：给设置页的「扫描报告」用，方便排查视频没被识别的原因
report = {}


def _is_export(path):
    low = path.lower()
    return any(('\\%s' % h) in low or ('/%s' % h) in low for h in EXPORT_HINTS)


def scan_clips(dirs, include_full_match=False):
    """返回 Clip 列表：优先用数据库信息，数据库里没有的视频按文件名判断。"""
    db_list = _db_clips()
    db = {os.path.normcase(c.path): c for c in db_list}
    result = dict(db)
    dir_stats = []
    disk_keys = set()
    for root in dirs:
        n = 0
        if not os.path.isdir(root):
            dir_stats.append((root, -1))
            continue
        for dirpath, dirnames, filenames in os.walk(root):
            dirnames[:] = [x for x in dirnames if x.lower() not in SKIP_DIRS]
            for f in filenames:
                if os.path.splitext(f)[1].lower() not in VIDEO_EXT:
                    continue
                n += 1
                p = os.path.normpath(os.path.join(dirpath, f))
                key = os.path.normcase(p)
                disk_keys.add(key)
                if key in result:
                    continue
                try:
                    st = os.stat(p)
                except OSError:
                    continue
                k = kills_from_name(f)
                exp = _is_export(p)
                result[key] = Clip(path=p, name=os.path.splitext(f)[0], kills=k,
                                   type_name='导出视频' if exp else '',
                                   source='name' if k else 'scan',
                                   time_ms=int(st.st_mtime * 1000), size=st.st_size)
        dir_stats.append((root, n))
    clips, missing = [], []
    for c in result.values():
        if not os.path.isfile(c.path):
            if c.source == 'db':
                missing.append(c)
            continue
        if not c.size:
            try:
                c.size = os.path.getsize(c.path)
            except OSError:
                pass
        clips.append(c)
    clips.sort(key=lambda c: c.time_ms, reverse=True)
    types = {}
    for c in db_list:
        types[c.type_name or '（空）'] = types.get(c.type_name or '（空）', 0) + 1
    report.clear()
    report.update(
        time=time.strftime('%Y-%m-%d %H:%M:%S'),
        dirs=dir_stats,
        dbs=list(_db_cache['dbs']),
        db_dirs=[d for d, _ in db_dirs()],
        errors=list(_db_cache['errors']),
        db_videos=len(db_list),
        missing=[(c.type_name, c.date_str, c.path) for c in sorted(missing, key=lambda c: -c.time_ms)],
        disk_only=[c for c in clips if c.source != 'db'],
        types=sorted(types.items(), key=lambda kv: -kv[1]),
        newest=clips[0].date_str if clips else '',
        multi=[(c.kills, c.date_str, c.agent, c.map, c.path) for c in clips if c.kills >= 5][:20],
    )
    return clips


def report_text():
    r = report
    if not r:
        return '还没有扫描。'
    L = ['扫描时间：%s' % r['time'], '']
    L.append('【视频目录】')
    for d, n in r['dirs']:
        L.append('  %s  →  %s' % (d, '不存在' if n < 0 else '%d 个视频文件' % n))
    if not r['dirs']:
        L.append('  （一个都没找到）')
    L.append('')
    L.append('【无畏时刻记录（加密数据库）】')
    for d in r['db_dirs']:
        L.append('  目录：%s' % d)
    for p, n_m, n_v, newest in r['dbs']:
        t = time.strftime('%Y-%m-%d %H:%M', time.localtime(newest / 1000)) if newest else '无'
        L.append('  %s：%d 场 / %d 个视频，最新一场 %s' % (os.path.basename(p), n_m, n_v, t))
    if not r['dbs']:
        L.append('  （没有读到任何记录）')
    for e in r['errors'][:8]:
        L.append('  读取失败：%s' % e)
    L.append('')
    L.append('【识别结果】')
    L.append('  记录里的视频：%d 个；其中文件已不存在：%d 个' % (r['db_videos'], len(r['missing'])))
    L.append('  只在硬盘上找到、记录里没有的视频：%d 个' % len(r['disk_only']))
    L.append('  最新的视频：%s' % (r['newest'] or '无'))
    L.append('  记录里的类型：' + '，'.join('%s %d' % kv for kv in r['types']))
    L.append('')
    L.append('【记录字段（排查云空间用）】')
    L.append('  对局字段：' + ', '.join(sorted(_fields['match'])))
    L.append('  视频字段：' + ', '.join(sorted(_fields['video'])))
    if _fields.get('upload'):
        L.append('  is_upload 取值：' + '，'.join('%s ×%d' % kv for kv in sorted(_fields['upload'].items())))
    if _fields['urls']:
        for k, n in sorted(_fields['urls'].items(), key=lambda kv: -kv[1]):
            L.append('  网络链接：%s（%d 个）' % (k, n))
    else:
        L.append('  网络链接：没有')
    if r['multi']:
        L.append('')
        L.append('【五杀】')
        for k, d, a, m, p in r['multi']:
            L.append('  %s  %s %s  %s' % (d, a, m, p))
    if r['missing']:
        L.append('')
        L.append('【记录里有但文件找不到（前 15 个）】')
        for t, d, p in r['missing'][:15]:
            L.append('  %s  %s  %s' % (d, t, p))
    if r['disk_only']:
        L.append('')
        L.append('【记录里没有、按文件名识别的视频（前 15 个）】')
        for c in r['disk_only'][:15]:
            L.append('  %s  %s  %s' % (c.date_str, data_label(c), c.path))
    return '\n'.join(L)


def data_label(c):
    return KILL_LABELS.get(c.kills) or c.type_name or '未识别'


def scan_replays(dirs, clips=None):
    by_match = {}
    for c in clips or []:
        if c.match_id:
            by_match.setdefault(c.match_id.lower(), []).append(c)
    out = []
    for root in dirs:
        if not os.path.isdir(root):
            continue
        for f in os.listdir(root):
            if not f.lower().endswith('.vrf'):
                continue
            p = os.path.join(root, f)
            try:
                st = os.stat(p)
            except OSError:
                continue
            mid = os.path.splitext(f)[0]
            m = re.search(r'[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}', mid)
            if m:
                mid = m.group(0)
            r = Replay(path=p, match_id=mid, time_ms=int(st.st_mtime * 1000), size=st.st_size)
            same = by_match.get(mid.lower()) or []
            if same:
                r.agent = same[0].agent
                r.map = same[0].map
                if same[0].time_ms:
                    r.time_ms = same[0].time_ms
                ks = sorted({c.kills for c in same if c.kills >= 3}, reverse=True)
                r.multikills = [KILL_LABELS[k] for k in ks]
            out.append(r)
    out.sort(key=lambda r: r.time_ms, reverse=True)
    return out


def fmt_size(n):
    n = float(n or 0)
    for u in ('B', 'KB', 'MB', 'GB'):
        if n < 1024:
            return '%.0f %s' % (n, u) if u in ('B', 'KB') else '%.1f %s' % (n, u)
        n /= 1024
    return '%.1f TB' % n


def fmt_dur(s):
    s = int(s or 0)
    return '%d:%02d' % (s // 60, s % 60) if s else ''
