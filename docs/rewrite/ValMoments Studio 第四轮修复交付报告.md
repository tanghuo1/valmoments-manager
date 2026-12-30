# ValMoments Studio 第四轮修复交付报告

日期：2026-12-30　分支：`rust-rewrite`　结论：**HOLD**（内部测试版，不替换 v0.26，不正式发布）

## 1. 版本与构建

| 项 | 值 |
|---|---|
| 基线（受测） | fb021a0db1fb58686d11c7f49e18049ac97e4b7a（CI 52522159292） |
| 本轮受测代码提交 | **d0b977a89344875e9d093db5b2272f42c64a3f26** |
| Actions | https://github.com/tanghuo1/valmoments-manager/actions/runs/52662786556 ，run_attempt=1，6 个作业全部 success（linux-tests、gate-selftest、ffmpeg、windows、compare、ledger） |
| 文档提交 | 本报告与证据副本所在提交（只改 `docs/`，不影响判定） |
| 安装包 | `ValMoments_Studio_0.1.0_x64-setup.exe`，8,044,441 字节（7.67 MiB），SHA-256 `f0d334c527228fb4d44ec604dc5b3d000d6a26c024930fced557fd50c7030b1f`，产物 `studio-windows/dist` |
| 台账 | ledger 作业由 `docs/rewrite/ledger.py` + `ledger-map.json` 生成；本机用同一提交、同一 run/attempt 复算，`acceptance.csv`、`benchmarks.csv` 与 CI 产物逐字节一致 |
| 证据 | `docs/rewrite/evidence/round4/`（before / after / ci-52662786556） |

工作区开工前状态：分支头 45f5007c（相对 fb021a0d 只改文档），无他人新提交；未重置、未合并 main。

## 2. 总体结论

- 72 项：PASS 13、NOT_RUN 46、BLOCKED 5、DEFERRED 8、FAIL 0（顶层与上轮相同，本轮不新增 PASS 声明）。新增用例全部通过，但它们补的是 T1～T5 的缺口，不能替代真机、冻结库、GPU 等仍缺的条件。
- 两项 P0：T1 用真实临时目录和文件证明恢复前当前编辑可找回、失败时文件与内存不变；T2 用「持久化 → 重启恢复 → 点重试」完整链路证明旧任务和来源不全的任务不会启动编码。
- T4：缺件、坏件现在会让依赖项失去通过资格，台账生成器退出 3；完整附件维持原判。
- 仍为 HOLD：关键真机验收（MATCH-02/03、UI/PLAY 人工项、GPU、冻结库、升级回退）未做；空闲内存仍高于 v0.26。

## 3. T1～T5 逐项

### T1 · P0 · 恢复旧草稿前保护当前编辑

- 修前：审核脚本 `independent-r3.cjs` 在基线前端得到 `S2.dirty_same_id_ui_guard=false`（new_project → later → apply_edit(remove) → reopen_pending → restore，无确认）。后端 `resolve_recovery(restore)` 直接替换会话并写会话草稿，当前编辑 C 与撤销记录丢失；`read_session` 把读不了/解析失败当成「没有」，`open_project` 只在草稿较新时保护。证据：`before/independent-r3/`、`before/e2e-fb021a0d/`（T1.script 失败）。
- 根因：恢复与关闭/打开共用「草稿比文件新才保护」的判断，同 ID 会话内恢复没有另存步骤；读失败与解析失败被合并成 None。
- 修复：
  - `crates/library/src/drafts.rs`：`DraftStore::restore_pending(current, expected_revision, protect, key)`——先核对修订号；读出并校验 B；当前有未保存内容或撤销记录时先把 C 另存为独立待恢复副本；原子写入 B；写失败则撤回刚另存的 C 副本，内存与文件保持原样；成功后才删除已消费的 B。`probe_session` 区分不存在 / 读不了 / 损坏 / 新格式。`archive_project` 另存内存工程。
  - `src-tauri/src/commands.rs`：`resolve_recovery` 接收 `expectedRevision` 并调用上述入口；`open_project` 只要会话草稿与工程文件不同（不看修改时间）或草稿读不了、损坏、来自新格式，就先原样归档（原始字节）再提示；`open_autosave` 在同 ID 有未保存修改时拒绝；`list_recoverable` 照列无法解析的草稿。
  - 前端 `Workbench.svelte`：有修改或撤销记录时先确认「另存当前并恢复 / 取消」；取消不发命令；成功后提示当前编辑已另存。
- 修后（Rust，真实临时目录）：`t1_restore_same_id_dirty`（修订号不符拒绝且文件清单不变；恢复后重启读盘 B 正确、C 逐项一致可找回；连点第二次不改文件；反向从 C 恢复）、`t1_restart_pick_older_pending`（崩溃后会话 C 与旧待恢复 B 并存，先选 B，C 仍在列表；只看列表不写文件）、`t1_unreadable_session_preserved`（损坏 JSON 与格式 99 均原样字节归档、不删除）、`t1_archive_failure_rollback`（另存失败与写会话失败两种注入：文件清单校验值不变、B 仍可读、会话仍为 C、撤销记录仍在）。A/B/C 的片段顺序和入出点各不相同。CI Core：81/81 通过。
- 正常对照：无修改时恢复不弹确认（原 `R7.recovery_choices` 照常通过）。
- 前端：新增 `E2E.T1.restore_confirm_dirty`；随包 `independent-r3.cjs` 原样运行，`S2.dirty_same_id_ui_guard` 由 false 变为 true（未改脚本断言）。
- 已知限制：磁盘满用写失败注入模拟（`VM_FAIL_SESSION_WRITE` 同路径），未在真实满盘的卷上跑；Tauri 命令本身没有独立的集成测试进程，测试覆盖的是命令调用的同一业务入口 `restore_pending`。

### T2 · P0 · 旧版或损坏的重试请求

- 修前（同一测试在修复前规则下运行，`VM_T2_BASELINE=1`，`before/t2-before.log`）：旧结构任务（失败、取消、中断）换成 B 后点重试全部「成功」，编码器每项启动 2 次（即导出了 B 的画面）；null、空数组、非数组、字段类型错误同样被放行；少一个源的任务靠读取时核对才拦下。
- 根因：后台把缺失或无法解析的 guards 退成空数组，只剩存在性检查；任务没有格式版本。
- 修复：导出请求写入 `schema: 2`；`vm_library::identity::validate_export_request` 统一校验格式版本、计划可解析、guards 是数组且与计划实际用到的唯一源一一对应（素材 ID 和路径都对上，无重复、无多余、无缺失）。入队前、`retry_job` 点重试前、后台开始读之前三处调用；失败返回 `RETRY_BLOCKED`，提示回工作台重新选择素材并重新导出，不重新采集当前文件身份冒充原素材。任务面板对旧任务不再显示「重试」，改为说明。
- 修后（CI Windows 媒体套件，真实 FFmpeg）：`T2.legacy_retry_no_guards`、`T2.partial_multi_source_guards`、`T2.malformed_guards` 共 11 个任务，点重试与绕过命令直接重试都得到 `RETRY_BLOCKED`，编码器启动 0 次，已有成片校验值不变，无临时文件。`T2.current_retry_control`：当前格式任务在源被换后拒绝（OUTPUT_CHANGED），源一致时重试首帧 192、末帧 193（A≈200，B≈20）。原 S3 五项照常通过。单元测试 `t2_request_validation_variants` 覆盖 12 种请求。
- 兼容性：上一版（fb021a0d）创建的导出任务即使带 guards，因没有格式版本也被判为旧任务、不可直接重试（只能查看并重新导出）。这是有意的保守选择。
- 已知限制：持久化用与数据库同构的 JSON 记录模拟进程重启，未经真实 SQLite 迁移与真实应用重启；GPU 编码器路径未覆盖。

### T3 · P1 · 重连到库外路径

- 修前：审核脚本 `S4.new_path_no_id`：未入库路径返回空 clip_id，界面不播放、I 禁用、重连入口消失（`before/independent-r3/outside.png`）。新加 e2e 在基线前端 `T3.register_and_reconnect`、`T3.null_id_fallback` 均失败。
- 修复：新增 `crates/library/src/reconnect.rs::resolve_target`——只登记所选的一个文件（不扫描父目录）；库里同路径记录与磁盘身份一致则沿用；不一致返回 `RECONNECT_STALE`，用户确认后才建立正确版本（换片：原记录移出该路径并保留收藏/对局，新文件另起 ID；同文件内容变化：版本 +1）；读不到文件不写库。`reconnect_media` 先换算并检查片段范围，再登记，返回的一定是可播放 ID。前端：素材不在库时显示「登记并重连 / 重新选择」；后端若仍返回空 ID，不提示成功、不播放、入口保留可重试。
- 修后：`t3_reconnect_unindexed_file`（库内正对照；库外只增加 1 条记录，兄弟文件未登记；读不到不写库）、`t3_same_path_stale_library`（同名换片未扫描时要求确认；确认后新 ID、身份与磁盘一致、原记录离线）、`t3_reconnect_persist_undo`（[1,2) 秒片段从 1/90000 换到 1/30000、起点 1001 后偏差 ≤ 一个源帧；保存重开一致；数据库路径一致；一次撤销回原引用）。e2e 新增 2 项通过；随包脚本空 ID 注入那条按设计仍为 false（未改脚本），且确认不打开视频。
- 已知限制：权限不足只测到「读不到不写库」；短素材、波形、拆分、删除保护与导出条码的真实应用联动未在原生窗口里跑。

### T4 · P1 · 缺少附件时关联用例仍然通过

- 修前：随包 `audit-ledger3.py` 对基线生成器四组场景：缺件、坏件时 VM-27/MED-03/MED-05 仍 PASS（`before/audit-ledger3.json`，断言 2/4 失败）。
- 修复：`ledger.py` 为每个用例确定必需附件（用例 evidence 是文件名时即必需，另按前缀补 play01-diag.json、perf02-memory.json、e2e-results.json）；附件缺失、校验失败或不在已验证清单时该用例记为 NOT_RUN 并写明附件路径与原因；无关附件缺失不影响其他套件；预期失败注入仍只用于机制自检。存在证据问题时生成器写完产物后退出 3。CI 新增步骤：运行 `docs/rewrite/tools/audit_ledger3.py`（随包脚本原样）并由 `check_audit_ledger3.py` 把四组预期写成断言。
- 修后：本机与 CI 四组断言全部通过（完整维持 PASS、退出 0；缺件和坏件三项 NOT_RUN、退出 3；错误 attempt 三项 NOT_RUN）。台账自检 18 → 29 项全部通过（新增 7 项 T4、4 项 T5），上轮 5 项 audit-gate 通过。本次 CI 无证据问题（evidence_problems 与 manifest_problems 均为空）。

### T5 · P1 · 统计次数单位

- 修前：上轮 CI 的 PERF-02 结构化次数为 315（300 次切换 + 15 次取消相加）；组合查询次数为「未知」。在基线判定上注入新异常：缺 ms、ms 为字符串、错画面却标 ok、序号越界 4 种被放行（`before/t5-baseline.log`）。
- 修复：`bench.rs` 单条切换须 ok 为真、got 与 expect 独立相等、ms 是 (0, 5000) 内的数值、序号在 0..100；重复序号只算一次。metrics 拆成 switches（次）、cancels（次）、recovery（轮）、stress（轮），各含计划/收到/有效/失败/缺失；每个窗口保存起止时刻、样本数、最大断档、均值、峰值和 CPU。新增 11 种注入，门禁自检注入共 24 种。台账按单位分别出数，新增「计数单位」「计数来源」列；组合查询从结构化原始记录取次数。
- 修后：CI 正常输入为切换 300/300、取消 15/15、恢复 3/3 轮、压力 3/3 轮；单元测试证明少一个恢复窗口时显示计划 3、有效 2、缺失 1，切换和取消照原始计数。gate-selftest 30/30。

## 4. A～D 完善结果

| 方向 | 本轮完成 | 未完成与原因 |
|---|---|---|
| A 检索 | 同一 50 次查询序列分别在 1,000 与 10,000 条固定规则合成索引上运行，原始逐次耗时入库。CI：1k P50 0.40 ms / P95 0.48 ms；10k P50 4.22 ms / P95 8.14 ms（检索层） | 「输入提交 → Rust 返回 → 首屏可用」三点同钟计时需要真实界面，未做；185 条冻结库仍 BLOCKED；迁移专项（重复导入、断盘、事务中断）未做 |
| B 快剪与交互 | T1/T3 前后端场景；24 条 Svelte 语法弃用清零（check 0 错误 0 警告），完整 e2e 40/40 | S9 原生失败回滚与保存重开、模板锁定/补选、UI-01～06 与 PLAY-01～04 专用环境验收未做 |
| C 拉伸导出 | 原有 Media 套件照常通过（CI 57/57），含 T2 多源导出 | 应用内排队到最终落盘的独立复核、两种独立播放器回看、GPU 编码器、旧版同机 105% 基线未做 |
| D 轻量化 | compare 作业新增按进程类型分解私有工作集（前台/最小化/恢复），见下表 | 隐藏页释放播放器、封面缓存上限、合并轮询等单变量实验未做（每项需 5 组交替，本轮优先 P0） |

### 性能对比（compare 作业，同一 GitHub windows-latest 虚拟机、空库、各 3 次启动 / 60 秒采样）

| 指标 | v0.26 | Rust（d0b977a8） | 说明 |
|---|---:|---:|---|
| 安装包 | 32.94 MiB | 7.67 MiB | 本次 8,044,441 字节 |
| 窗口出现中位数 | 1184 ms | 67 ms | 进程启动到主窗口句柄，不等于首屏可用 |
| 前台空闲私有工作集均值 | 51.6 MiB | 68.4 MiB | 新版 +16.8 MiB |
| 最小化私有工作集均值 | 30.8 MiB | 53.1 MiB | 旧版在 60 秒内从 51.6 逐步降到 11.1 |
| 还原后 20 秒均值 | 17.8 MiB | 48.3 MiB | 新增指标 |
| 前台空闲 CPU | 0.091% | 0.130% | 均 <1% |

Rust 版前台分解（MiB）：主进程 3.8、WebView2 浏览器 23.8、渲染 20.4、GPU 8.4、工具 8.4、crashpad 1.9。最小化后：主进程 2.3、浏览器 18.5、渲染 14.1、GPU 3.4、工具 7.5。结论：多出的内存几乎全部在 WebView2 进程，主进程只有 2～4 MiB；下一步实验应针对渲染进程（隐藏时释放播放器与帧缓存），不是 Rust 端。

压力（PERF-02，CI）：基线 70.3 MiB；峰值 370.0 / 333.9 / 324.2 MiB；恢复 65.8 / 64.1 / 61.6 MiB，CPU 0.066% / 0.020% / 0.093%；切换 300 次、取消 15 次全部有效。PLAY-01 诊断（帧回调，非可见首帧）：50/50，P50 23.5 ms，P95 30.1 ms。

## 5. 新增用例与原任务映射

| 新增用例 | 映射 |
|---|---|
| TEST.vm-library.drafts::tests::t1_*（4）、E2E.T1.restore_confirm_dirty | VM-25 |
| T2.*（4，媒体套件）、TEST.vm-library.identity::tests::t2_request_validation_variants | VM-23、MED-06、VM-24 |
| TEST.vm-library.reconnect::tests::t3_*（3）、E2E.T3.*（2） | VM-25、VM-19 |
| TEST.vmtest.bench::tests::t5_units_are_separate、GATE.inject_*（新增 11） | PLAY-01、PERF-02、VM-33 |
| BENCH.query_1k | VM-13 |
| E2E.audit_independent_r3、LEDGER.t4_*（7）、LEDGER.t5_*（4）、AUDIT_LEDGER3.*（4） | 判定机制自检，不计入产品通过数 |

前端原 37 项全部保留并通过，新增 3 项（另加随包脚本 1 项判定）。

## 6. 下一轮独立审核建议优先重跑

1. `independent-r3.cjs`（预期 known_target=true、dirty_guard=true、new_path_no_id=false 且不打开视频）与 `audit-offline.cjs`。
2. `cargo test -p vm-library drafts reconnect identity`，重点看 t1_*、t3_*、t2_*；`VM_MEDIA_ONLY=t2` 跑 vmtest media（可加 `VM_T2_BASELINE=1` 看修前对照）。
3. `audit_ledger3.py` + `check_audit_ledger3.py` 用 52662786556 的产物重放四组场景。
4. 台账复算：`python docs/rewrite/ledger.py artifacts out d0b977a89344875e9d093db5b2272f42c64a3f26 52662786556 1`。
5. 参数化的 `verify-ci.py` 本轮未写，审核方需替换 SHA、run 与安装包校验值后复用。

## 7. 仍需专用环境、设备或授权

- 真实新对局：MATCH-02/03。
- 专用测试机（会抢焦点）：UI-01～06、PLAY-01～04 可见计时、窄窗/DPI、Alt+F4、VFR/120 fps/HEVC。
- 硬件：NVENC/QSV/AMF（VM-22）。
- 授权的匿名冻结库（185 条）：VM-01、13、32、DATA-04。
- 干净虚拟机快照：VM-34 安装/升级/降级/断电/卸载。
- 旧版同机同参数导出基线：105% 速度目标。

发布判断：T1、T2 的数据风险在自动化范围内已排除，T4 不再错误签收，但关键真机验收不足，继续 **HOLD**。
