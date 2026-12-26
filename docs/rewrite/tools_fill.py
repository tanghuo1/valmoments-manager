# 按 CI 运行 51926188360（提交 caec287f）与沙箱结果回填 acceptance.csv / benchmarks.csv。只写实测值；未测写 NOT_RUN/BLOCKED。
import csv, sys
C = 'caec287fef84d18b1e859d0bb3842f5d1cc04bfa'
CI = 'GitHub Actions windows-latest 虚拟机（无 GPU 编码器，WebView2 158，软件解码）'
SB = 'Linux aarch64 沙箱（cargo test）'
E = 'docs/rewrite/evidence/ci-51926188360/'
V = 'desktop/scripts/verify.ps1 -Group <core|media|package|ui|bench>'
A = {
 'VM-01': ('BLOCKED', '', 'v0.26 发布构建已固定（main ee1f634）并在 CI compare 作业隔离测得体积/窗口/静置；185 条冻结库与四种画幅真实样本不在 CI 中', E+'compare/', '缺用户 185 条冻结库快照与真实画幅样本；旧版不能隔离 AppData，日常机比较禁止'),
 'VM-02': ('NOT_RUN', '', '素材库快剪首页、卡片、预览、篮子、导出已实现（UI.smoke 启动 377 ms）', E, '需玩家盲测挑片，不模拟用户反馈'),
 'VM-03': ('PASS', CI, '安装包 7.61 MiB，安装目录 24.31 MiB；标识 com.valmoments.studio 与旧版独立；静默安装/启动/卸载通过，残留 0', E+'*-package/summary.json', ''),
 'VM-04': ('NOT_RUN', CI, '诊断版 PLAY-01：50/50 正确画面，P50 25 ms，P95 29.2 ms（帧回调计时+画布条码，非录屏）；Range 全部 206', E+'*-bench/play01-diag.json', '真机 SSD 原片与可见窗口录屏取证未做'),
 'VM-05': ('NOT_RUN', SB, 'ACLOS 本地记录（WonderfulDb/WeGameWonderfulDb 解密）来源 + 生产合并引擎已实现，MATCH-01 七个检查点通过', 'desktop/crates/library/tests/', '真实机器新录制自动匹配（MATCH-02/03）需用户电脑'),
 'VM-06': ('PASS', CI, '静置 CPU 0.188%，私有工作集均值 66 MiB/峰值 67.3 MiB，最多 7 进程；退出残留 0', E+'*-package/perf01-idle.json', 'CI 虚拟机值，真机复测待做'),
 'VM-07': ('PASS', CI, 'Media 组 34/34 通过（内置精简 FFmpeg + libx264）：拉伸圆形比例、四角、原生 16:9 不二次拉伸、三段拼接、快速改比例', E+'*-media/media-cases.json', ''),
 'VM-08': ('PASS', CI, 'MED-02.g（VFR）与 MED-02.h（120fps 长 GOP）帧定位与输出帧数通过', E+'*-media/media-cases.json', ''),
 'VM-09': ('PASS', CI, 'verify.ps1 五组在 CI 运行，输出 summary.json/exit-codes.txt；core=0 media=0 package=0 ui=0，bench=2 仅因 BENCH.compare 需隔离旧版目录', E+'exit-codes.txt', ''),
 'VM-10': ('PASS', SB, '迁移中断回滚、版本号、WAL、外键、只读打开等单元测试通过', E+'cargo-test.log', ''),
 'VM-11': ('PASS', SB, '扫描：新增/移动/删除/临时文件忽略/重复识别测试通过；目录监听已接入', E+'cargo-test.log', 'Windows 真实大目录差异扫描未计时'),
 'VM-12': ('NOT_RUN', SB, 'MATCH-01 通过；回放 .vrf 关联按 match_id，未知不当否定', 'desktop/crates/library/tests/', 'MATCH-02/03 真机未测'),
 'VM-13': ('PASS', SB, '旧版 config.json 只读导入（收藏按路径、覆盖按 normcase、清单幂等）测试通过', E+'cargo-test.log', '用户真实旧数据迁移未测'),
 'VM-14': ('PASS', CI, '组合查询 10k：P50 4.88 ms，P95 5.95 ms', E+'*-media/search10k.json', ''),
 'VM-15': ('PASS', SB, '收藏、标签、手动覆盖（含 0）优先、撤销测试通过', E+'cargo-test.log', ''),
 'VM-16': ('PASS', SB, '删除进回收站/移动/重命名的数据库一致性测试通过（Linux 用替身）', E+'cargo-test.log', 'Windows 真回收站行为未在真机确认'),
 'VM-17': ('PASS', CI, '缩略图缓存、配额与清理；PKG 测试资料目录无越界写入', E+'*-package/summary.json', ''),
 'VM-18': ('PASS', CI, '播放身份 (clip_id, media_version, session_seq, seek_seq)；PLAY-01 诊断 50/50 无串片', E+'*-bench/play01-diag.json', '真机计时未测'),
 'VM-19': ('PASS', CI, 'Range/206 媒体协议：351 次请求全部 206，无 416', E+'*-bench/play01-diag.json', ''),
 'VM-20': ('NOT_RUN', '', '入出点、波形、逐帧已实现', '', '需人工在真实窗口验证手感（PLAY-02/03）'),
 'VM-21': ('PASS', CI, '工程 V1 读写、渲染计划编译、累计帧/样本取整测试通过；MED-03 每帧来源正确', E+'*-media/media-cases.json', ''),
 'VM-22': ('PASS', CI, '编码器探测运行：NVENC/AMF/QSV/MF 在 CI 不可用（无 GPU），libx264 可用并选中', E+'*-media/media-cases.json', 'GPU 编码器需真机验证'),
 'VM-23': ('PASS', CI, '单片拉伸 960×720→1280×720 与 1440×1080→1920×1080 各 600 帧通过', E+'*-media/media-cases.json', ''),
 'VM-24': ('PASS', CI, 'MED-05 音画同步、静音段无残留、晚起声/短音频补齐通过', E+'*-media/media-cases.json', ''),
 'VM-25': ('PASS', CI, 'MED-04 击杀速剪 18 秒模板导出通过', E+'*-media/media-cases.json', ''),
 'VM-26': ('PASS', CI, 'MED-06 取消、磁盘满、源丢失、编码失败、同名冲突、源文件不被修改通过；PERF-02 中 15 次编码中取消全部成功', E+'*-media/media-cases.json', ''),
 'VM-27': ('PASS', SB, '任务队列：排队/取消/重试/重启后中断标记/进度节流测试通过', E+'cargo-test.log', ''),
 'VM-28': ('NOT_RUN', '', '预览=导出共用渲染计划；B6 变化版通过', E+'*-media/media-cases.json', '预览与成片逐帧肉眼对比需人工'),
 'VM-29': ('PASS', CI, 'PERF-02（CI）：三轮×100 次切片+5 次取消导出，恢复 66.3/61.6/61.4 MiB，基线 78.5 MiB，错误 0；末轮峰值 353 MiB（含导出中 ffmpeg 进程）', E+'*-bench/perf02-memory.json', '真机复测待做'),
 'VM-30': ('PASS', CI, 'PERF-03：恢复值不逐轮增长，末轮较基线 -17.1 MiB；退出残留 0', E+'*-bench/perf02-memory.json', ''),
 'VM-31': ('NOT_RUN', '', '设置页、诊断导出已实现', '', '需人工检查'),
 'VM-32': ('PASS', CI, '安装/卸载不触碰旧版目录与 %APPDATA%\\ValMomentsManager；新旧可并存回滚', E+'*-package/summary.json', '用户真机并存未测'),
 'VM-33': ('NOT_RUN', '', '', '', '试用轮次需用户参与，不模拟反馈'),
 'VM-34': ('BLOCKED', CI, '新旧对比（隔离 VM）：安装包 34,540,275 → 7,977,152 字节；安装目录 119,855,244 → 25,488,730 字节；窗口出现 旧 [5545,1843,866] ms / 新 [119,67,69] ms；静置 CPU 旧 0.078% / 新 0.117%；私有工作集 旧 50.8 / 新 65.5 MiB', E+'compare/', '导出耗时新旧对比无旧版自动化入口，185 条库首屏对比缺快照'),
 'VM-35': ('NOT_RUN', '', '', '', '干净 Windows 真机安装待做（CI 已在全新虚拟机安装）'),
 'VM-36': ('NOT_RUN', '', '', '', '替换决定依赖必过项全部 PASS；当前为 HOLD'),
}
for k in ['VM-37','VM-38','VM-39','VM-40','VM-41','VM-42','VM-43','VM-44']:
    A[k] = ('DEFERRED', '', '只预留接口（EffectSpec、EventCandidate、ExternalProjectExporter、MatchSource、jobs Handler）', 'docs/rewrite/EXTENSIONS.md', '基础版范围外')
for k in ['UI-01','UI-02','UI-03','UI-04','UI-05','UI-06','PLAY-02','PLAY-03']:
    A[k] = ('NOT_RUN', '', '', 'docs/rewrite/manual-checks.md', '需要人工在真实窗口操作')
A.update({
 'DATA-01': ('PASS', SB, '单元测试通过', E+'cargo-test.log', ''), 'DATA-02': ('PASS', SB, '单元测试通过', E+'cargo-test.log', ''),
 'DATA-03': ('PASS', SB, '单元测试通过', E+'cargo-test.log', ''), 'DATA-04': ('PASS', SB, '单元测试通过', E+'cargo-test.log', ''),
 'DATA-05': ('PASS', SB, '单元测试通过', E+'cargo-test.log', ''), 'DATA-06': ('PASS', SB, '单元测试通过', E+'cargo-test.log', ''),
 'MED-01': ('PASS', CI, '拉伸/等比/旋转/非方形/单片拉伸 a、b 全部通过', E+'*-media/media-cases.json', ''),
 'MED-02': ('PASS', CI, 'g、h 通过', E+'*-media/media-cases.json', ''), 'MED-03': ('PASS', CI, '5 项通过', E+'*-media/media-cases.json', ''),
 'MED-04': ('PASS', CI, '18 秒模板通过', E+'*-media/media-cases.json', ''), 'MED-05': ('PASS', CI, '4 项通过', E+'*-media/media-cases.json', ''),
 'MED-06': ('PASS', CI, '6 项通过', E+'*-media/media-cases.json', ''),
 'PLAY-01': ('NOT_RUN', CI, '诊断：50/50，P50 25 ms，P95 29.2 ms', E+'*-bench/play01-diag.json', '需可见窗口录屏/采样取证（真机）'),
 'PLAY-04': ('NOT_RUN', '', '', '', '需真机'),
 'MATCH-01': ('PASS', SB, '7 个检查点通过（生产合并引擎）', 'desktop/crates/library/tests/', ''),
 'MATCH-02': ('NOT_RUN', '', '', '', '需用户电脑新录制'), 'MATCH-03': ('NOT_RUN', '', '', '', '需用户电脑新录制'),
 'PERF-01': ('PASS', CI, 'CPU 0.188%，均值 66 MiB，峰值 67.3 MiB，7 进程', E+'*-package/perf01-idle.json', 'CI 虚拟机值'),
 'PERF-02': ('PASS', CI, '基线 78.5 MiB；峰值 176.7/164/353 MiB（峰值含导出中 ffmpeg）；恢复 66.3/61.6/61.4 MiB；错误 0', E+'*-bench/perf02-memory.json', 'CI 虚拟机值'),
 'PERF-03': ('PASS', CI, '不逐轮增长，末轮较基线 -17.1 MiB；退出残留 0', E+'*-bench/perf02-memory.json', ''),
})
p = 'docs/rewrite/acceptance.csv'
rows = list(csv.reader(open(p, encoding='utf-8-sig')))
for r in rows[1:]:
    if r[0] in A:
        st, env, act, ev, why = A[r[0]]
        r[6] = st; r[7] = C if st != 'DEFERRED' else ''; r[8] = env; r[9] = V if env == CI else ('cargo test --workspace' if env == SB else r[9]); r[10] = act; r[11] = ev; r[12] = why
w = csv.writer(open(p, 'w', encoding='utf-8-sig', newline='')); w.writerows(rows)
miss = [r[0] for r in rows[1:] if r[0] not in A]
print('acceptance', len(rows)-1, 'missing', miss)
import collections; print(collections.Counter(r[6] for r in rows[1:]))

B = {
 1: ('34540275 字节 = 32.94 MiB', 'compare/sizes.txt'), 2: ('7977152 字节 = 7.61 MiB（不含 WebView2 运行时，系统自带）', 'compare/sizes.txt'),
 3: ('119855244 字节 = 114.30 MiB', 'compare/sizes.txt'), 4: ('25488730 字节 = 24.31 MiB', 'compare/sizes.txt'),
 6: ('0（基础功能无额外下载）', ''),
 21: (None, ''), 22: ('P50 4.88 ms / P95 5.95 ms（10000 条，查询层）', '*-media/search10k.json'),
 25: ('0.078 %（CI 隔离 VM，空库）', 'compare/perf-old.json'), 26: ('0.117 %（compare 作业）；0.188 %（package 作业）', 'compare/perf-new.json'),
 27: ('50.8 MiB', 'compare/perf-old.json'), 28: ('65.5 MiB（compare 作业）；66 MiB（package 作业）', 'compare/perf-new.json'),
 30: ('1732 ms（libx264，10 秒 600 帧，含校验）', '*-media/media-cases.json'), 32: ('3551 ms（libx264，10 秒 600 帧，含校验）', '*-media/media-cases.json'),
 38: ('5416 ms（30 秒，libx264）', '*-media/media-cases.json'), 39: ('3354 ms（18 秒，libx264）', '*-media/media-cases.json'),
 40: ('0', '*-package/summary.json'),
 46: ('353 MiB（末轮，含导出中 ffmpeg）', '*-bench/perf02-memory.json'), 48: ('61.4 MiB（末轮恢复）', '*-bench/perf02-memory.json'),
}
NOTE = {k: '不提供旧版对应自动化入口/缺 185 条库快照或真机，未测' for k in range(1, 51)}
p = 'docs/rewrite/benchmarks.csv'
rows = list(csv.reader(open(p, encoding='utf-8-sig')))
for i, r in enumerate(rows[1:], 1):
    if i in B and B[i][0]:
        r[8] = 'run 51926188360 / ' + C[:8]; r[9] = 'GitHub windows-latest（无 GPU）'; r[10] = 'Windows Server，WebView2 158.0'
        r[11] = 'libx264 软件编码' if i in (30, 32, 38, 39) else ''; r[12] = '1'; r[13] = '0'; r[14] = B[i][0]; r[16] = E + B[i][1]; r[17] = 'CI 虚拟机参考值，非真机'
    else:
        r[14] = 'NOT_RUN'; r[17] = r[17] or ('真机/冻结库/GPU 条件不具备' if 'Rust' in r[7] else '旧版无自动化入口或需隔离真机')
w = csv.writer(open(p, 'w', encoding='utf-8-sig', newline='')); w.writerows(rows)
print('bench filled', sum(1 for i in B if B[i][0]))
