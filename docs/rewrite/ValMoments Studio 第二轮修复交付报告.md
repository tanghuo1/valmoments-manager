# ValMoments Studio 第二轮修复交付报告

- 日期：2026-12-27
- 仓库：tanghuo1/valmoments-manager，分支 `rust-rewrite`
- 审核基线：`737cad62d53db1b22443a14cc4184660b4e0e04d`（第一轮审核包副本：`docs/rewrite/review-round1/`）
- 代码受测提交：`bb545fc152316fb54e30089ab3fd0e379e12f6dc`，GitHub Actions run `52065354605`，7 个作业全部成功（ffmpeg、linux-tests、gate-selftest、windows、compare、ledger）
- 最终提交：见交付消息（在受测提交之后只改了 `docs/`：本报告、台账、证据副本；`ledger.py` 只改了一个判定标签文字）
- 安装包：CI 产物 `studio-windows` 内 `dist/ValMoments_Studio_0.1.0_x64-setup.exe`（8,004,674 字节 = 7.63 MiB）。不发正式 Release；旧版 v0.26（`main` / `ee1f634`）正式发布入口保持不变
- **结论：HOLD。** 自动必测项全部通过，第一轮 R1–R8 均已复现、修复并有回归测试；但真机人工项、真实新录像（MATCH-02/03）、GPU 编码器、185 条冻结库口径仍未完成，按规则不能放行替换旧版

---

## 1. 第一阶段：测试与验收机制

| 第一轮问题 | 处理 | 证据 |
|---|---|---|
| 工作流 `exit 0`，失败也绿 | 删除全部 `exit 0`。每个套件步骤用 verify.ps1 真实退出码结束；后续步骤 `if: !cancelled()` 继续跑以保留证据，但作业结论为失败；Linux 作业 `set -o pipefail` | `.github/workflows/desktop.yml` |
| `-Group` 与 `-Suite` 不一致，`-Group Preflight` 实际跑 All | `-Group` 定义为 `-Suite` 的别名；`[CmdletBinding()]` + `ValidateSet`；另外自查命令行，拒绝 PowerShell 默认接受的前缀缩写（`-Suit`）与未知参数，均在执行前退出且不生成结果目录 | GATE.unknown_suite / unknown_param / group_alias |
| 缺依赖时脚本自身第 105 行报错 | 每个套件先查工具，缺失时为本套件全部必测项写 BLOCKED（kind=environment），summary 完整，退出 2；套件异常统一记 `SCRIPT.<套件>` FAIL | GATE.inject_missing_dep、GATE.missing_dep_summary_complete |
| run_id 只到秒 | run_id = 时间 + 套件 + 6 位随机串 | summary.json |
| 一个总退出码代表全部 Rust 测试 | 逐条解析 cargo test，生成 `TEST.<crate>.<测试名>`（CI 解析到 48 条），台账按具体测试名引用 | core.test.log、summary.json |
| 验收表编号与证据错配、`tools_fill.py` 回填 PASS | 删除 `tools_fill.py`。台账只能由 `docs/rewrite/ledger.py` 按 `ledger-map.json`（生成器 `docs/rewrite/tools/ledger_map_gen.py`）从原始 summary.json 生成：只采信同一提交、非 dirty、非注入、非合成输入的结果；同一 case 多次出现取最差；任一必过子项 FAIL → FAIL；缺失 → NOT_RUN/BLOCKED；需要人工/真机证据的项即使自动部分全过也只能 NOT_RUN | `docs/rewrite/acceptance.csv`、`evidence/ci-52065354605/ledger/` |
| 分母随实际样本缩小、缺样本仍通过 | PLAY-01 诊断分母固定 10 段 × 5 轮 = 50；PERF-02 固定 3 轮 × 100 次切片 + 3 轮 × 5 次「编码已开始」后取消且终态为已取消；基线与每轮恢复各要 ≥50 个样本；判定移入 `vmtest analyze-bench`，有单元测试 | `tools/vmtest/src/bench.rs` |
| 诊断/人工项混入通过 | summary 区分 build_status / automated_status / release_status（恒 HOLD）；manual、live 项不影响退出码，也永远不会被写成 PASS | summary.json |

### 主动失败注入（CI gate-selftest 作业，run 52065354605 中 12/12 通过）

| 注入 | 期望 | 实际 |
|---|---|---|
| `-Group Preflite`（拼错） | 非 0 且不运行 | 退出 1，0 个结果目录 |
| `-Suit Core`（前缀缩写） | 非 0 且不运行 | 退出 2，0 个结果目录 |
| 零条视频 / 缺 1 个样本 / 错帧 | 退出 1 | 退出 1 |
| 缺 1 次取消终态 / 缺 1 次切片 / 缺第 2 轮恢复采样窗口 | 退出 1 | 退出 1 |
| 缺 cargo | 完整 BLOCKED，退出 2 | 退出 2，13 条用例，无脚本异常 |
| 一条失败断言（`VM_INJECT_FAIL=1`） | 退出 1 | 退出 1 |

放行门在本轮开发中真实拦下了三次问题（都已修复）：run `52058835840` PERF-01 进程组被 PID 复用误计成 142 个进程 / 856 MiB（FAIL）；run `52060767593` 脚本变量大小写冲突导致 Bench 找不到 vmtest（BLOCKED）；run `52062448633` 采样实际约 1.36 秒一次、60 秒窗口只有 44 个样本（FAIL）。

---

## 2. R1～R8 逐项修复说明

### R1 播放后时长与控制按钮
- 根因：素材库用 `player?.info` 派生，Player 是普通类，媒体信息到位不会触发 Svelte 更新；且有两个重复订阅。
- 修复：`player.ts` 只对外发完整快照（state、info、time、error、session_seq、seek_seq、clip_id、media_version）；打开成功拿到媒体信息立即发出，不等首帧；失败会话清空 info；Library 单一订阅写入 `$state.raw` 快照。I/O 结果必须属于发起时的会话与当前预览素材；单片导出画布交给 Rust 统一计算。
- 回归：`R1.wide_duration_and_controls`、`R1.export_range_8_to_18`（8.000～18.000 秒 → in=720000、out=1620000）、`R1.stale_response_ABA`、`R1.load_failure_then_recover`、`R1.autoplay_off`、`R1.narrow_right_click`、`R1.no_page_errors`。
- 对照：基线时长 `00:00.000 / 00:00`、五个按钮全部禁用；修复后 `/ 00:33`、全部可用（截图 `evidence/round2/before/r1-library-wide.png` 与 `evidence/ci-52065354605/*-ui-*/e2e/r1-library-wide.png`）。

### R2 关闭保护
- 修复：统一 `settleProject()`（关闭窗口、打开其他工程、新建工程、重建模板草稿共用）。三选：保存并退出 / 不保存退出 / 取消；取消、Esc、点遮罩都留在原窗口；保存必须带确认时的修订号（后端 `save_project(expected_revision)` 不符返回 STALE），成功且修订号未变才销毁；保存失败（磁盘满、不可写、保存期间新编辑）不退出，保留编辑栈；放弃需二次确认并删除草稿。重建模板草稿放弃时保留旧草稿作锁定来源。
- 回归：`R2.cancel_keeps_window`、`R2.esc_keeps_window`、`R2.disk_full_keeps_window`、`R2.unwritable_keeps_window`、`R2.stale_save_keeps_window`、`R2.save_then_destroy`、`R2.discard_needs_confirm`。基线 7 项全部失败（取消也发送了 destroy）。

### R3 播放段与选中段不一致
- 修复：工作台「选中即显示」——单击片段会把该段素材暂停载入到入点，选中段与画面始终是同一段；I/O 与拆分只在画面素材 ID 与媒体版本和选中段一致时可用；帧定位带令牌（选择代数、片段、工程修订、素材），等待期间任一变化丢弃旧结果；PTS 以字符串提交（Rust 端 `Edit` 的 PTS 字段改为接受字符串，BigInt 精度）。
- 回归：`R3.select_B_marks_B`（B 的 1/60000 网格）、`R3.slow_resolve_discarded`、`R3.split_uses_selected_media`。基线前两项失败（A 的帧定位写入 B 的入点）。

### R4 隐藏播放器、时间线越界、串音
- 修复：离开素材库时停播并释放解码会话（`suspend()`），回来时在原位置暂停恢复；片段出点用 `requestVideoFrameCallback` 逐帧检查，到排他出点停在最后一帧，接下一段或停止（离开帧回调再换源，避免部分 Chromium 渲染进程崩溃）；接缝短预览到后段 1 秒即停；时间线播放键状态与真实状态同步。
- 回归：`R4.hidden_library_paused`、`R4.no_playback_on_templates`、`R4.timeline_stops_at_out`（1 秒段停在 ≤1.06 s）、`R4.seam_preview_stops`。基线前三项失败。

### R5 旧库迁移
- 修复：预检逐条保留原行号（缺 path 与清单内重复行也列出并说明原因），提交按原行号取原始数据，不再按位置配对；同修订（或补齐账号后）重导只补空字段；修订号可来自清单；人工值只补空不覆盖（手工 0、收藏优先）；素材、人工值、标签、锚点与对局关联同一事务提交（`matchsync::ingest_tx`），提交前失败整体回滚。
- 回归：`legacy::tests::r5_missing_path_rows_do_not_shift_fields`、`r5_account_backfill_reimport_and_manual_priority`、`r5_interrupted_commit_rolls_back_everything`，以及只用基线公开接口写的复现测试 `tests/repro_round1.rs`。
- 对照：复现测试在基线 `737cad62` 上 0/4 通过（`evidence/round2/before/rust-repro-737cad62.log`），修复后 4/4。

### R6 同路径换文件与文件操作
- 修复：数据库 v2 增加 `content_sig`（文件 64 KiB 之后 64 KiB 的摘要）与 `superseded_by`；扫描时文件身份变化，或已完成录像（≥128 KiB）中段内容不同 → 视为另一个文件：旧记录（收藏、对局、工程引用都在它上面）移出路径并标离线说明原因，新文件另起新 ID；原地续录保留 ID、媒体版本 +1；被取代记录的来源记录不再继承给新文件。文件操作计划冻结大小、修改时间、卷与文件号、内容签名、媒体版本，执行前逐项重核，任一不同中止该项；离线素材不进入可执行计划；单个删除先生成快照再确认同一份快照；受保护集合包含打开的、已保存的工程与自动保存草稿，执行时重新计算；工程里库记录已变化的素材禁止导出，需要重新连接。
- 回归：`scan::tests::r6_overwrite_in_place_vs_continued_recording`、`fileops::tests::r6_plan_snapshot_rechecked_before_apply`、`scan::tests::diff_scan_offline_rename_replace`（已更新语义）、`repro_round1.rs` 两项（基线失败）。

### R7 工程自动保存、恢复与兼容
- 修复：新建、编辑、撤销、重做、重连后都写自动保存；失败原因进入工程视图并在工作台显示；打开工程时自动保存比文件新 → 恢复草稿 / 保留原版 / 稍后处理；启动时列出孤儿草稿（含从未保存的新工程）可打开；拒绝打开或覆盖更高版本程序写的工程文件。
- 回归：`R7.autosave_error_visible`、`R7.recovery_choices`；Rust 端 `project::tests` 版本与未知字段保留测试。
- 未覆盖：真实窗口崩溃后重启的人工演练（manual-checks.md）。

### R8 画幅准确性
- 修复：Rust 唯一画幅函数 `canvas::canvas_for(源几何, 预设, 高度)` 与 `aspect_label(DAR)`；新增「原始比例」预设，按显示宽高比（计入 SAR 与旋转）；快剪与导出页只传画幅与高度，不再在前端按 16:9 重算宽度；原生 16:9 不再显示成 5:3。成片校验增加：SAR 未知单列（测试要求实测 1:1）、DAR 与尺寸一致、音视频时长与计划一致、首尾与每个接缝前解码。
- 回归：`canvas::tests::r8_original_canvas_and_labels`（16:9、4:3、16:10、64:27、43:18、≈16:9、PAL 非方形、旋转）、Media `R8.original_nonsquare`（1440×1080 SAR 4:3 → 1920×1080，圆比 1.332）、`R8.original_16x10_resized`（1152×720）、`R8.verify_sar_and_seams`、`R8.verify_detects_mid_corruption`、前端 `R8.native_16x9_label`。

---

## 3. 修复前后对照

| 测试组 | 基线 737cad62 | 修复后 |
|---|---|---|
| 前端交互回归（R1–R4、UI-02） | 21 项中 2 项通过（本机 Chromium，`evidence/round2/before/e2e-results-737cad62.json`） | 26/26 通过（CI Windows Edge + H.264；本机 Chromium + WebM 同样 26/26） |
| R5/R6 复现测试（只用基线接口） | 0/4 | 4/4 |
| Media 组 | 34 项 | 38 项 + 单片拉伸各 5 次计时，全部通过 |
| 工作流对失败的反应 | 测试失败仍绿 | 失败注入 12/12 被拦下；本轮真实拦下 3 次问题 |

---

## 4. CI 52065354605 关键数据（GitHub windows-latest，无 GPU，软件解码）

- 基础安装目录 24.38 MiB（exe 5.38 MiB、ffmpeg 18.99 MiB），安装包 7.63 MiB；旧版 114.30 MiB / 32.94 MiB
- 空库静置：CPU 0.101%，私有工作集均值 63.1 MiB，61 个样本，最多 7 个进程（旧版 0.046% / 51.2 MiB）
- PLAY-01 诊断（帧回调 + 画布读条码，非可见计时）：50/50 正确，P50 31.5 ms，P95 36.2 ms
- PERF-02：基线 72.6 MiB；三轮峰值 367.8 / 332.1 / 326.3 MiB（含导出 ffmpeg）；恢复 63.4 / 62.0 / 57.9 MiB，CPU 0.046% / 0.046% / 0.053%；300 次切片全部正确，15 次编码开始后取消全部终态为已取消
- PERF-03：末轮恢复较基线 −14.7 MiB，无逐轮增长；退出 10 秒后无遗留进程
- 万条检索 P95 7.76 ms（检索层，不含界面）
- 单片拉伸（含成片校验）中位数：960×720→1280×720 2169 ms，1440×1080→1920×1080 4460 ms（各 5 次）；三段 30 秒 7037 ms、模板 18 秒 4438 ms（各 1 次，样本不足）

## 5. 72 项验收与 50 条性能记录

`docs/rewrite/acceptance.csv`、`docs/rewrite/benchmarks.csv`（由 ledger.py 从 run 52065354605 的原始结果生成，CI 的 ledger 产物里有同一份）：

- 验收：**PASS 13 · NOT_RUN 46 · BLOCKED 5 · DEFERRED 8 · FAIL 0**
- 与第一轮（PASS 40）相比 PASS 变少，是规则变严的结果：需要人工或真机证据的项不再因自动部分通过而记 PASS。46 项 NOT_RUN 中 40 项的自动部分已全部通过，只差人工/真机证据；其余 6 项（VM-20、VM-35、VM-36、PLAY-04、MATCH-02、MATCH-03）没有可在 CI 运行的自动化子项
- BLOCKED：VM-01、VM-13、VM-32、DATA-04（需要 185 条冻结库）、VM-34（升级/降级/断电回退需真机演练）
- 性能 50 条：18 条有实测（含 4 条旧版对照），其余写明缺测原因（旧版无自动化导出入口、需要真机/冻结库/GPU）

## 6. 自动化脚本与原始结果

- 入口：`desktop/scripts/verify.ps1 -Suite Preflight|Core|Media|UI|Package|Bench|BenchAnalyze|LiveMatch|LiveMatchRecheck|GateSelfTest|All`
- 前端交互回归：`desktop/ui/e2e/run.cjs`（真实生产构建 + 真实解码 + 模拟后端，记录每条 IPC 请求）
- 判定与取证：`vmtest analyze-bench`、`vmtest bench-fixture`、`vmtest livematch-watch`、`vmtest livematch-recheck`
- 台账：`docs/rewrite/ledger.py`、`ledger-map.json`
- 原始结果：`docs/rewrite/evidence/ci-52065354605/`（各套件 summary.json、日志、e2e 截图、perf01-idle.json、perf02-memory.json、play01-diag.json、gate-selftest、compare、ledger、linux）；修复前：`docs/rewrite/evidence/round2/before/`；本机修复后：`evidence/round2/after-local/`

## 7. 尚未解决、未验证或受环境限制

1. 真实新录像自动关联（MATCH-02/03）：已有取证工具与步骤，需要你真机打一局，目前 NOT_RUN。历史导入（DATA-01、VM-10）已单独通过
2. 人工项：UI-01～06 真实窗口走查、PLAY-01 可见画面计时（录屏）、PLAY-02/03/04、全屏截图、真实回收站、强制关闭后恢复
3. GPU 编码器（NVENC/AMF/QSV/MF）在 CI 上不可用，未验证
4. 185 条冻结库口径（首屏、组合查询 45 条复现、三种规模）与旧版同机导出 105% 对照
5. 代理缓存与缓存配额（VM-20）未自动化；升级/降级/断电回退（VM-34）未演练
6. 前端回归使用模拟后端：证明界面状态与发出的请求正确；真实文件读写由 Rust 测试与 Media 组覆盖，二者之间的 IPC 粘合只有真实窗口冒烟覆盖
7. 已知遗留：Svelte 非阻塞警告；本机 pnpm 12 与锁文件的构建脚本提示（CI 用 pnpm 9 无问题）

## 8. 给独立审核的复测说明

1. 拉取 `rust-rewrite` 最终提交，或直接下载 run `52065354605` 的 `studio-windows` 产物
2. Windows（PowerShell 7）：
   - `./desktop/scripts/verify.ps1 -Suite GateSelfTest`（应退出 0：12 项注入全部被识别）
   - `./desktop/scripts/verify.ps1 -Group Core`、`-Suite Media`、`-Suite Package`、`-Suite UI`、`-Suite Bench`（依次；Media 需要 `desktop/ffmpeg-bin`，来自 CI 产物 `ffmpeg-win`）
   - 故意改坏任一断言或删掉 ffmpeg-bin，确认退出码变为 1 或 2
3. 交互缺陷复测：`cd desktop/ui && pnpm install --frozen-lockfile && pnpm run build && node e2e/run.cjs out`（使用系统 Edge）；也可直接用审核包里的 `repro/*.cjs` 对新构建复跑
4. R5/R6：`cargo test -p vm-library`；把 `docs/rewrite/evidence/round2/before/repro_round1.rs` 放到基线源码 `desktop/crates/library/tests/` 下运行可看到 0/4
5. 台账复算：`python3 docs/rewrite/ledger.py <下载的全部产物目录> out bb545fc152316fb54e30089ab3fd0e379e12f6dc 52065354605`
6. 真机：按 `docs/rewrite/manual-checks.md`，MATCH-02 用 `-Suite LiveMatch -TestProfile <独立资料目录>`，MATCH-03 用 `-Suite LiveMatchRecheck`
