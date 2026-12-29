# ValMoments Studio 第三轮修复交付报告

日期：2026-12-29（Asia/Shanghai）　分支：`rust-rewrite`　结论：**HOLD（内部测试版，不替代 v0.26，不发布正式版）**

## 0. 版本与运行

| 项 | 值 |
|---|---|
| 审核基线 | 受测提交 `bb545fc152316fb54e30089ab3fd0e379e12f6dc`、文档提交 `51dd7e17b5b1ca68d7badc3486625d5074e37470`（审核包 ValMoments-Review-52065354605） |
| 本轮受测提交 | `fb021a0db1fb58686d11c7f49e18049ac97e4b7a` |
| 本轮 CI | [Actions 52522159292](https://github.com/tanghuo1/valmoments-manager/actions/runs/52522159292)，6 个作业（ffmpeg、linux-tests、gate-selftest、windows、compare、ledger）全部成功，重试次数 1 |
| 中间运行（保留，未作验收） | 52511679435（提交 b1d51ee1：测试全过，证据清单脚本在 Windows 控制台输出中文时报编码错，作业判失败）；52516466823（提交 2c882476：内存回收实验，`cargo fmt` 未通过判失败，实测数据用于第 7 节的撤回决定） |
| 最终提交 | 本报告所在的 rust-rewrite 最新提交（只改 docs：本报告与证据副本，不改代码；代码与受测提交 fb021a0d 相同） |
| 安装包 | CI 产物 `studio-windows` → `dist/ValMoments_Studio_0.1.0_x64-setup.exe`，8,034,198 字节（7.66 MiB），SHA-256 `5f641a34e5f9ca5eb36ace1d324cafce55d44225744ea0f97f4d9a2fdb92899a` |
| `main` | 仍是 v0.26（`ee1f634`），未改动 |

更正第二轮报告：第二轮 CI 是 6 个作业，不是 7 个。

## 1. 本轮实际完成的工作

1. S1～S9 九项全部按修复计划书处理。每项先写会失败的回归（或在修复前代码上复现），再改实现，修复后复跑失败用例和正常对照。修复前后证据都在仓库 `docs/rewrite/evidence/round3/`。
2. 验收取数机制重做（S7）：CI 各作业生成 `evidence-manifest.json`（完整提交号、运行号、重试次数、平台、作业、每个文件的 SHA-256），台账生成器只读清单里校验一致的文件；次数改为结构化字段。
3. 性能判定收紧（S8）：PLAY-01 按 10 个不同素材 × 5 轮逐轮核对，PERF-02 按每轮 100 个不同序号、5 个不同且已开始编码的取消任务核对，采样窗口要求覆盖时长、断档和内存值齐全。
4. 完善计划：前端检查从 1 个错误 + 31 条警告降到 0 错误 + 24 条（剩下的全是 Svelte 语法弃用提示）；手动集锦和模板集锦各补到 5 次导出计时；compare 作业新增「最小化后台」采样；试了一项后台内存优化，同条件实测没有收益，已撤回。
5. 重新跑了全部自动化：Rust 单元/集成测试、前端类型检查/单测/构建、原有 26 项与新增 11 项前端交互回归、审核随包离线脚本、Media 52 项、Package、UI 真实窗口冒烟、Bench（10×5 播放诊断 + 3 轮 × (100 切换 + 5 次编码中取消)）、门禁失败注入 19 项、台账自检 18 项 + 审核随包台账脚本 5 项。

## 2. S1～S9 逐项结果

| 编号 | 修复前（可复现） | 根本原因 | 修改 | 修复后 | 回归测试 |
|---|---|---|---|---|---|
| S1 P0 错误移除上一段 | bb545fc1 构建上新增 S1 九项全部 FAIL；审核脚本 audit-offline.cjs 退出 1（选 A 再点离线 B，Delete 发出 remove(s1)） | 选中与播放共用 `shownId`；`show()` 遇离线段提前返回，选中停在上一段 | `Workbench.svelte`：独立 `selectedId` 与 `shownId`；点选先更新选择、作废等待中的帧定位、停旧画面，再看能否播放；离线/变更段显示属性与「重新连接」，禁用 I/O、拆分、逐帧、直接预览；Delete 只对当前选中且存在于当前工程的片段，在输入框和弹窗里让给控件；按钮改名「从时间线移除」，说明「不删除本地文件」；↑/↓ 切换选择；换工程、撤销后清空失效选择；重连成功后自动显示 | 9 项 S1 回归 + 审核脚本全部 PASS（本机 Chromium 与 CI Edge 两处） | `E2E.S1.offline_B_selected_delete`、`changed_B_selected_delete`、`first_offline`、`all_offline`、`slow_A_after_B`、`keyboard_select`、`undo_then_reselect`、`switch_project_then_delete`、`reconnect_then_delete`、`E2E.audit_offline_round2`；每项同时检查可见选择、发出的命令参数和最终工程 |
| S2 P0 稍后处理后草稿被覆盖 | 代码路径确认：恢复草稿与会话自动保存同一路径，手动保存会删除它；bb545fc1 构建上 `S2.later_keeps_pending_reenter` FAIL | 待决恢复副本与当前编辑副本没有分开身份 | 新模块 `crates/library/src/drafts.rs`：打开工程发现较新草稿时先原子移到 `.autosave/pending/<工程ID>-<时间>-<序号>.vmproj` 并写元数据（原工程 ID、时间、来源、段数、SHA-256），成功后才可编辑；归档失败则只读打开、原草稿留在原处；会话草稿记录本会话最后写入的摘要，保存/放弃只清本会话写的那份；「恢复」在会话草稿写成后才删副本；「保留原版」先确认并说明会删除哪份；恢复列表可再次进入（`reopen_pending`），工作台左栏和空页常驻「待恢复的草稿」；文件引用保护覆盖 pending 目录 | 4 项 Rust 文件级测试 + 1 项界面回归 PASS | `drafts::tests::s2_later_then_edit_save_keeps_pending_draft`（A 原件、B 草稿 → 稍后 → 改 C → 自动保存 → 手动保存 → 重开，B 内容逐字节一致）、`s2_stale_owner_cannot_clear_newer_draft`、`s2_two_pendings_corrupt_and_explicit_discard`（两份待决、损坏不读也不删、只删明确放弃的那份）、`s2_archive_failure_keeps_original`（写失败注入）、`E2E.S2.later_keeps_pending_reenter` |
| S3 P0 同路径换片导错素材 | 按修复前规则（只查文件存在）运行同一组测试：入队核对与开始读取前两个时点均 FAIL，导出的是 B（首帧亮度 35、末帧 32，A≈200） | 库版本在重扫前不变，文件存在检查无法判断磁盘仍是原片 | 新模块 `crates/library/src/identity.rs`：身份 = 卷号 + 文件号 + 大小 + 修改时间 + 64 KiB 内容签名，区分离线 / 已换片 / 仍在写入；`MediaRef.ident` 在建立引用时记录素材库扫描时的身份；只核对时间线实际用到的源；在计划、入队、开始读取前、编码结束、发布前五处核对；Windows 编码期间以只共享读取的方式打开源文件（替换、改写、删除都会失败）；不符即删除临时文件、不发布、不覆盖已有目标 | Linux（无法锁文件）：4 个换片时点全部拒绝且无临时文件、输出目录不变；Windows CI：开始前换片被拒，编码中替换/改写被锁住，导出的仍是 A（首帧 192、末帧 193）；稳定源对照正常导出 | `S3.stable_control`、`S3.swap_before_queue`、`S3.swap_before_read`、`S3.swap_during_encode`、`S3.rewrite_during_encode`、`identity::tests::s3_identity_offline_replaced_changing` |
| S4 P1 重连时间偏移与错误引用 | 静态风险，用最小用例证实：[90000,180000) 在 1/90000 下是 1～2 秒，直接搬到 1/30000 会变成 3～6 秒且能通过旧的长度检查 | 重连只替换素材对象，不换算区间；新路径不在库里时沿用旧 clip_id | `edit::rescale_range`：旧 PTS 减旧起点 → 有理数换算 → 加新起点，入点向上、出点向下取整到新时间基刻度，超范围拒绝（不截断）；新编辑 `Edit::Reconnect` 一次更新素材和所有引用片段（含锁定片段），一条撤销；新路径在库里用库里的 ID/版本/身份，不在库里则不沿用旧 ID 并记录磁盘身份；数据库错误与「没找到」分开 | 换算、非零起点、不能整除、短片拒绝、多段引用一次撤销全部 PASS | `edit::s4_tests::s4_rescale_between_time_bases`、`s4_reconnect_is_one_undo_and_updates_locked`；界面重连流程见 `E2E.S1.reconnect_then_delete` |
| S5 P1 迁移预检与提交之间换片 | 新增回归在修复前 FAIL：预检后同路径换成另一个文件，提交照常写入 | 未入库文件只比较 action 与空 ID | 预检项带文件身份（`PreviewItem.ident`），提交时重算，任一不同则整批作废，不继承收藏、手动击杀与对局；预检快照由后端保存，提交只认后端那份，重复提交被拒 | PASS；原 3 条素材、1 收藏、1 人工覆盖的幂等样例保持不变 | `legacy::tests::s5_file_swapped_between_preview_and_commit_is_stale`（new→new 换片、重复提交、reuse→同号改写、失联后回来、稳定对照幂等） |
| S6 P1 已移出的素材阻止导出 | 静态风险，代码确认离线/变更判断遍历全部 media | 移出时间线的素材为撤销保留在 media 里 | `ProjectV1::used_media_ids()`；离线、变更、导出依赖和身份核对只看时间线实际引用；撤销后恢复依赖 | PASS | `edit::s6_s9_tests::s6_removed_or_replaced_media_is_not_a_dependency`（移除 B、替换 B、B 仍被另一段引用、撤销恢复） |
| S7 P1 台账接受来源不明证据 | 审核脚本 audit-gate.py 在 51dd7e17 生成器上 5 项中 4 项 FAIL | 目录全量搜集；缺 commit/dirty 照收；次数从文字推断 | `docs/rewrite/tools/evidence_manifest.py` + `ledger.py` 只读已验证清单；summary 必须显式写 commit 且 dirty 为 false；媒体耗时只取已采信目录；compare 只认 compare 作业的清单；记录生成器提交与受测提交；次数取结构化 metrics，缺字段写「未知」，新增「缺失次数」列 | 审核脚本 5/5、自检 18/18（CI 与本机） | `docs/rewrite/tools/ledger_selftest.py`：缺提交、缺/空/真 dirty、他人提交、注入、合成、无清单、错运行、旧重试、清单他提交、清单后篡改、缺附件、重复清单、旧提交媒体耗时排除、49 成功 + 1 缺失显示 49/0/1 且未达标、只有文字时次数为「未知」 |
| S8 P1 样本完整性漏洞 | 在 bb545fc1 判定代码上注入 7 种新缺陷，全部「放行」 | 只数总数，缺 ws 当 0，峰值窗不检查 | `tools/vmtest/src/bench.rs`：10 个不同素材、每轮恰好各一次且与第 1 轮集合相同、5 轮齐、画面码等于预期、耗时有限且 0～5 秒；每轮 100 个不同序号、5 个不同且已开始编码后取消的任务；采样窗口要求 ≥50 个样本、覆盖 ≥55 秒、断档 ≤3 秒、内存值齐全、CPU 计数不倒退；压力区间样本与内存值也要齐；输出结构化 metrics | 新注入 7 种全部拦下；真实 CI 原始数据（审核包与本轮）仍判 PASS | `bench::tests::every_injection_blocks_release`（13 种注入）、`s8_metrics_are_structured`；门禁 `GATE.inject_one_clip_50`、`duplicate_fill`、`negative_ms`、`duplicate_cancel`、`missing_ws`、`missing_peak_window`、`short_dense_window` |
| S9 P2 替换产生两次撤销 | bb545fc1 构建上 `S9.replace_one_undo` FAIL：替换发出 add_to_project + apply_edit 两次编辑 | 前端两步实现 | 新命令 `replace_segment`：添加素材（如需要）与替换合成一次后端编辑，一次修订号校验、一条撤销、一次自动保存；锁定、修订冲突、失败时工程原样 | PASS | `edit::s6_s9_tests::s9_add_and_replace_is_one_undo_and_atomic`、`E2E.S9.replace_one_undo` |

审核结论没有发现误判；S4、S6 两项静态风险已用最小用例确认可达并修复。同类问题检查：素材库的 Delete 早已按高亮对象处理（UI-02 回归保留），文件批量操作的执行前复核沿用第二轮的 r6 测试；草稿目录纳入引用保护扫描。

## 3. 完善计划执行结果（A～E）

**A 素材库与迁移**：S3/S5 的文件身份已用于导出和迁移。185 条冻结库、「三杀 芮娜」45 条复现、1,000/10,000 条三点计时（提交、Rust 返回、首屏绘制）仍需要用户冻结库，VM-01、VM-13、VM-32、DATA-04 保持 BLOCKED。10,000 条合成索引检索层 P50 6.64 ms、P95 10.75 ms（不含 IPC 和渲染）。外接盘拔出、真机回收站未测。MATCH-01 只签收合成事件；MATCH-02/03 需要真实新对局，NOT_RUN。

**B 快剪与工作台**：选择/播放分离、离线段处理、重连换算、替换单次撤销、草稿归档与再次进入都已完成并有回归。前端检查：1 个类型错误（Workbench 打开素材时 clip_id 可能为空）与 7 条可访问性/响应性警告已修（时间线改为 listbox/option 并带 aria-selected、分类页签去掉 aria-pressed、列表项补 Enter、波形 canvas 改为响应式状态、去掉冗余 role）；剩余 24 条全部是 Svelte 5.63 的语法弃用提示（14 条 `class:`、10 条 `{@const}`），不影响功能，按计划留作单独提交。UI-01～06 的真实窗口走查、原生标题栏关闭、Alt+F4、缩放矩阵没有做。

**C 拉伸与导出**：CI 随包 ffmpeg 下 Media 52 项全过，包括 960×720→1280×720 与 1440×1080→1920×1080 物理拉伸（SAR 1:1、DAR 16:9、圆标横纵比 1.3308、四角保留）、原始比例、非方形像素、16:10、旋转、三段拼接切点、模板 18 秒、音画同步（19 个脉冲，最大偏差 9.9 ms）、取消、盘满、重名、缺源、编码器失败回退、源文件不变、S3 换片五项。手动 30 秒与模板 18 秒各补到 5 次。NVENC/QSV/AMF/MF 在 CI 不可用，VM-22 硬件部分保持 NOT_RUN；两种外部播放器回看、真实界面点击导出未做。

**D 性能与轻量化**：见第 7 节。尝试「后台时降低 WebView2 内存目标」，同条件实测无收益，已撤回；新增最小化后台采样。185 条冻结库口径、冷/热启动分开、可交互时间仍未测。

**E 延期项**：VM-37～44 保持 DEFERRED，没有引入任何推理模型或重型依赖，手机传输保持停用。

## 4. 修复前后对比

| 检查 | 修复前 | 修复后 |
|---|---|---|
| 前端交互回归（同一套 37 项，本机 Chromium） | bb545fc1 构建 27/37（S1 七项 + S1 脚本、S2、S9 失败） | 37/37；CI Edge 上 37 项 + 审核脚本全部 PASS |
| 审核脚本 audit-offline.cjs | 退出 1，两种情况都发出 remove(s1) | 退出 0，只移除 s2 |
| S3 换片导出（Linux 系统 ffmpeg） | 3 PASS / 2 FAIL（导出 B） | 5/5 |
| S5 迁移换片 | FAIL（照常写入） | PASS |
| S7 审核台账脚本 | 1/5 | 5/5；新增自检 18/18 |
| S8 新注入 7 种 | 7 种全部放行 | 全部拦下 |
| 前端检查 | 1 错误、31 警告 | 0 错误、24 警告（全部语法弃用） |
| 门禁失败注入 | 12 项 | 19 项全部识别 |

## 5. 新增与修改的测试

- Rust：`identity::tests::s3_identity_offline_replaced_changing`；`drafts::tests::` 4 项；`legacy::tests::s5_file_swapped_between_preview_and_commit_is_stale`；`edit::s4_tests::` 2 项；`edit::s6_s9_tests::` 2 项；`bench::tests::s8_metrics_are_structured`，`every_injection_blocks_release` 从 6 种注入扩到 13 种。
- Media：`S3.stable_control` 等 5 项（`VM_MEDIA_ONLY=s3` 可单跑，`VM_S3_BASELINE=1` 按修复前规则跑出对照）；手动/模板集锦各 5 次计时。
- 前端：`e2e/run.cjs` 新增 S1 九项、S2 一项、S9 一项；审核脚本 `e2e/audit-offline.cjs` 原样收入 UI 套件（`E2E.audit_offline_round2`）；模拟后端补了撤销栈、移除、替换、重连、待恢复草稿。
- 台账：`docs/rewrite/tools/ledger_selftest.py`（18 项）、`audit_gate_round2.py`（审核原脚本）在 gate-selftest 和 ledger 作业里运行。
- 原有测试一条未删，没有放宽阈值或断言。

## 6. 测试结果（CI 52522159292，提交 fb021a0d）

| 套件 | 结果 |
|---|---|
| Core（fmt、clippy 正确性、Rust 逐条测试 59 条、前端类型检查与单测） | 72/72 PASS |
| Media（随包 ffmpeg，libx264） | 52/52 PASS |
| Package（打包、隔离安装、空闲资源、卸载、旧版不受影响） | 16/16 PASS |
| UI（前端交互 37 项 + 审核脚本 + 真实窗口冒烟 + 退出残留） | 49 PASS，7 项人工 NOT_RUN（UI-01、03～06、PLAY-02、PLAY-03） |
| Bench（PLAY-01 诊断、PERF-02/03） | 11 PASS，2 项 NOT_RUN（PLAY-01 可见计时、PLAY-04） |
| GateSelfTest（Linux） | 19/19 |
| 台账自检 + 审核台账脚本 | 18/18 + 5/5 |
| linux-tests（cargo test + 系统 ffmpeg Media 参考） | 成功 |
| ledger | 5 份 summary 全部采信，183 个文件通过清单校验；门禁自检与注入运行全部被排除 |

原始证据：仓库 `docs/rewrite/evidence/ci-52522159292/`（台账输出、compare、各套件 summary 与关键结果、证据清单、门禁与台账自检结果）；完整原始产物以 Actions 运行页的 artifacts 为准。修复前后对照在 `docs/rewrite/evidence/round3/before/` 与 `after-local/`。

模拟、诊断、真实操作的区分：前端回归用模拟后端（只证明界面状态和发出的命令）；PLAY-01.diag 是应用内帧回调计时（诊断）；真实窗口只有冒烟和退出残留；人工走查一项都没做，全部记为 NOT_RUN。

## 7. 新旧版本性能与资源（CI compare 作业，同一台一次性 Windows 虚拟机，空库）

| 指标 | 旧版 v0.26 | Rust 版 | 说明 |
|---|---|---|---|
| 安装包 | 34,540,275 字节（32.94 MiB） | 8,034,198 字节（7.66 MiB） | −76.7% |
| 安装目录 | 119,855,244 字节（114.30 MiB） | 25,647,962 字节（24.46 MiB；exe 5.47 MiB、ffmpeg 18.99 MiB，系统 WebView2 另计） | −78.6% |
| 窗口出现（3 次原值） | 5748 / 3217 / 1196 ms | 140 / 69 / 61 ms | 只是主窗口句柄出现，不等于可交互；样本少 |
| 前台空闲 60 秒，CPU | 0.078% | 0.117% | 均 <1% |
| 前台空闲，平均私有工作集 | 51.2 MiB | 68.1 MiB | 新版多 16.9 MiB；进程数 1 对 7（WebView2） |
| 最小化后台 60 秒，平均私有工作集 | 28.1 MiB | 51.9 MiB | 本轮新增口径 |
| 退出 10 秒后残留 | 0 | 0 | |

另一独立记录 PERF-01（Package 套件，隔离配置）：61 个样本，CPU 0.135%，平均 69.3 MiB，峰值 76.4 MiB，最多 8 个进程。两种口径分开列，不混用。

**空闲内存分析与优化尝试**：新版的增量来自 WebView2 的多进程（浏览器、GPU、渲染、网络、存储等 7 个进程），Rust 主进程本身很小。本轮试了「主窗口失焦且未播放时把 WebView2 内存目标设为 Low」，在 run 52516466823 做同条件对照：开启时最小化后台 53.4 MiB、前台 66.1 MiB；关闭时最小化后台 49.9 MiB、前台 70.1 MiB。差别在采样噪声内，没有收益，按「无实测收益不保留」撤回，只保留最小化后台采样口径。原始数据在 `docs/rewrite/evidence/round3/memtrim-experiment-52516466823/`。空闲内存仍高于旧版，这是已知差距，不是已解决项。

**Rust 版专项（CI，无独显）**：
- PLAY-01 诊断（帧回调，不是可见画面计时）：10 个素材 × 5 轮，收到 50、正确 50、失败 0、缺失 0，P50 40.3 ms，P95 49.0 ms。
- PERF-02：基线 73.0 MiB；三轮峰值 388.1 / 331.3 / 328.8 MiB；恢复 63.5 / 61.7 / 59.3 MiB，恢复 CPU 0.093% / 0.060% / 0.046%；300 次切换、15 次编码中取消全部符合（结构化：计划 315、收到 315、失败 0、缺失 0）。
- PERF-03：末轮恢复较基线 −13.7 MiB，不逐轮增长；退出残留 0。
- 导出耗时（libx264，含成片校验，各 5 次）：960×720→1280×720 中位数 2278 ms；1440×1080→1920×1080 中位数 4189 ms；三段手动 30 秒中位数 6500 ms；模板 18 秒中位数 4283 ms。没有旧版同机对照，不能判定「不超过旧版 105%」。
- 10,000 条组合查询：检索层 P50 6.64 ms、P95 10.75 ms（不含 IPC 与界面渲染；结构化次数未接入，性能表写「未知」）。

## 8. 72 项验收台账（由 ledger.py 从本轮清单生成，未手填）

统计：**PASS 13 · NOT_RUN 46 · BLOCKED 5 · DEFERRED 8 · FAIL 0**，与第二轮相同。原因：本轮新增的 S1～S9 必过子项都通过了，但没有一项因此满足「自动部分全过且无需人工」的条件；需要人工、真机、冻结库、GPU 或真实新对局的项不会自动变成 PASS。46 项 NOT_RUN 中，绝大多数是自动部分全部通过、只差人工或真机证据。完整表格见附件 acceptance.csv。

|编号|第二轮|第三轮|自动子项|说明（缺测或失败原因）|
|---|---|---|---|---|
|VM-01|BLOCKED|BLOCKED|0/0|需要用户 185 条冻结库快照、四种画幅真实样本与隔离同机旧版基线；CI compare 作业只有空库对比|
|VM-02|NOT_RUN|NOT_RUN|3/3|自动部分全部通过；仍需人工/真机：三名玩家无说明挑片与窄窗状态矩阵走查|
|VM-03|PASS|PASS|4/4||
|VM-04|PASS|PASS|4/4||
|VM-05|NOT_RUN|NOT_RUN|2/2|自动部分全部通过；仍需人工/真机：MATCH-02 真机无旧版、无清单的新录像（LiveMatch 套件）|
|VM-06|NOT_RUN|NOT_RUN|3/3|自动部分全部通过；仍需人工/真机：用户点击计时、拖动、代理与 HEVC 降级矩阵（PLAY-01～04 真机）|
|VM-07|NOT_RUN|NOT_RUN|5/5|自动部分全部通过；仍需人工/真机：两种外部播放器回看对照|
|VM-08|NOT_RUN|NOT_RUN|2/2|自动部分全部通过；仍需人工/真机：原型评审：新录像、可见计时与原生回退判据需人工评审|
|VM-09|PASS|PASS|2/2||
|VM-10|PASS|PASS|7/7||
|VM-11|NOT_RUN|NOT_RUN|3/3|自动部分全部通过；仍需人工/真机：真机移盘、录制完成与外接盘重连|
|VM-12|NOT_RUN|NOT_RUN|1/1|自动部分全部通过；仍需人工/真机：MATCH-02/03 真机新录像、重启、断连恢复（LiveMatch 套件）|
|VM-13|BLOCKED|BLOCKED|3/3|「三杀 芮娜」45 条复现需要 185 条冻结库|
|VM-14|NOT_RUN|NOT_RUN|1/1|自动部分全部通过；仍需人工/真机：失效封面重新生成与虚拟列表实片录屏|
|VM-15|PASS|PASS|13/13||
|VM-16|NOT_RUN|NOT_RUN|2/2|自动部分全部通过；仍需人工/真机：真机回收站与部分失败重试|
|VM-17|NOT_RUN|NOT_RUN|6/6|自动部分全部通过；仍需人工/真机：PLAY-02 真机快速实点与可见首帧|
|VM-18|NOT_RUN|NOT_RUN|3/3|自动部分全部通过；仍需人工/真机：全屏、截图同秒不覆盖、连播在真实窗口复核|
|VM-19|NOT_RUN|NOT_RUN|9/9|自动部分全部通过；仍需人工/真机：PLAY-03 真机跨 GOP 逐帧与代理回切|
|VM-20|NOT_RUN|NOT_RUN|0/0|仍需人工/真机：代理切换与缓存上限实测（未实现自动化）|
|VM-21|NOT_RUN|NOT_RUN|5/5|自动部分全部通过；仍需人工/真机：21:9 屏预览与成片构图对照|
|VM-22|NOT_RUN|NOT_RUN|2/2|自动部分全部通过；仍需人工/真机：NVENC/AMF/QSV/MF 真机实测|
|VM-23|NOT_RUN|NOT_RUN|14/14|自动部分全部通过；仍需人工/真机：强制关闭后识别未完成任务（真机）|
|VM-24|NOT_RUN|NOT_RUN|10/10|自动部分全部通过；仍需人工/真机：安装版从首页真实导出 10 秒成片回放|
|VM-25|NOT_RUN|NOT_RUN|18/18|自动部分全部通过；仍需人工/真机：重启恢复草稿、另存、单素材重连（真实窗口）|
|VM-26|NOT_RUN|NOT_RUN|18/18|自动部分全部通过；仍需人工/真机：真实窗口拖排与波形|
|VM-27|PASS|PASS|5/5||
|VM-28|NOT_RUN|NOT_RUN|2/2|自动部分全部通过；仍需人工/真机：接缝短预览缓存失效与无残音（真实窗口试听）|
|VM-29|NOT_RUN|NOT_RUN|4/4|自动部分全部通过；仍需人工/真机：UI-05 模板页锁定、候选不足与补选（真实窗口）|
|VM-30|NOT_RUN|NOT_RUN|3/3|自动部分全部通过；仍需人工/真机：模板重跑另存不覆盖与预览一致（真实窗口）|
|VM-31|NOT_RUN|NOT_RUN|1/1|自动部分全部通过；仍需人工/真机：重复文件界面与五杀/收藏默认保护真机复核|
|VM-32|BLOCKED|BLOCKED|1/1|185、1000、10000 三种规模全套数据需要冻结库与真机|
|VM-33|NOT_RUN|NOT_RUN|6/6|自动部分全部通过；仍需人工/真机：优化前后体积拆分与真机三轮负载|
|VM-34|BLOCKED|BLOCKED|2/2|升级/降级/断电回退演练需要真机或隔离虚拟机手动执行|
|VM-35|NOT_RUN|NOT_RUN|0/0|仍需人工/真机：设备矩阵与两轮真实试用|
|VM-36|NOT_RUN|NOT_RUN|0/0|仍需人工/真机：默认版本切换评审（需全部关键项与两轮试用）|
|VM-37|DEFERRED|DEFERRED|0/0|V2.1 后续增强阶段，本轮不计成功或失败|
|VM-38|DEFERRED|DEFERRED|0/0|V2.1 后续增强阶段，本轮不计成功或失败|
|VM-39|DEFERRED|DEFERRED|0/0|V2.1 后续增强阶段，本轮不计成功或失败|
|VM-40|DEFERRED|DEFERRED|0/0|V2.1 后续增强阶段，本轮不计成功或失败|
|VM-41|DEFERRED|DEFERRED|0/0|V2.1 后续增强阶段，本轮不计成功或失败|
|VM-42|DEFERRED|DEFERRED|0/0|V2.1 后续增强阶段，本轮不计成功或失败|
|VM-43|DEFERRED|DEFERRED|0/0|V2.1 后续增强阶段，本轮不计成功或失败|
|VM-44|DEFERRED|DEFERRED|0/0|V2.1 后续增强阶段，本轮不计成功或失败|
|UI-01|NOT_RUN|NOT_RUN|2/2|自动部分全部通过；仍需人工/真机：4 种尺寸 × 3 种缩放真机截图|
|UI-02|NOT_RUN|NOT_RUN|13/13|自动部分全部通过；仍需人工/真机：真实窗口延迟首帧与 Enter|
|UI-03|NOT_RUN|NOT_RUN|1/1|自动部分全部通过；仍需人工/真机：Esc 回原列表位置、隐藏选择批量确认（真实窗口）|
|UI-04|NOT_RUN|NOT_RUN|5/5|自动部分全部通过；仍需人工/真机：4:3/16:9 对照、撤销重排、保存重开（真实窗口）|
|UI-05|NOT_RUN|NOT_RUN|1/1|自动部分全部通过；仍需人工/真机：模板页锁定第二段、移除候选、补选（真实窗口）|
|UI-06|NOT_RUN|NOT_RUN|2/2|自动部分全部通过；仍需人工/真机：真实窗口双击提交、取消、盘满、重试|
|DATA-01|PASS|PASS|4/4||
|DATA-02|PASS|PASS|2/2||
|DATA-03|PASS|PASS|9/9||
|DATA-04|BLOCKED|BLOCKED|2/2|185 条冻结快照 45 条复现需要用户库|
|DATA-05|NOT_RUN|NOT_RUN|3/3|自动部分全部通过；仍需人工/真机：真机回收站|
|DATA-06|PASS|PASS|4/4||
|MED-01|NOT_RUN|NOT_RUN|8/8|自动部分全部通过；仍需人工/真机：双外部播放器核对与 16:10/超宽屏实机|
|MED-02|NOT_RUN|NOT_RUN|2/2|自动部分全部通过；仍需人工/真机：UI 实际选点（PLAY-03 真机）|
|MED-03|PASS|PASS|5/5||
|MED-04|NOT_RUN|NOT_RUN|1/1|自动部分全部通过；仍需人工/真机：模板重开、锁定、另存不覆盖（真实窗口）|
|MED-05|PASS|PASS|4/4||
|MED-06|NOT_RUN|NOT_RUN|12/12|自动部分全部通过；仍需人工/真机：进程中断后恢复草稿重试（真机）|
|PLAY-01|NOT_RUN|NOT_RUN|3/3|自动部分全部通过；仍需人工/真机：可见正确画面计时（录屏/外部采样），真实 SSD 原片|
|PLAY-02|NOT_RUN|NOT_RUN|1/1|自动部分全部通过；仍需人工/真机：发布版快速实点 10 轮|
|PLAY-03|NOT_RUN|NOT_RUN|3/3|自动部分全部通过；仍需人工/真机：真机跨关键帧逐帧与代理回切|
|PLAY-04|NOT_RUN|NOT_RUN|0/0|仍需人工/真机：2 分钟录像在扫描与导出并发下的稳态播放（未自动化）|
|MATCH-01|PASS|PASS|1/1||
|MATCH-02|NOT_RUN|NOT_RUN|0/3|缺少或未通过：MATCH-02.fields、MATCH-02.latency、MATCH-02.same_match|
|MATCH-03|NOT_RUN|NOT_RUN|0/1|缺少或未通过：MATCH-03|
|PERF-01|NOT_RUN|NOT_RUN|2/2|自动部分全部通过；仍需人工/真机：已建库首屏与 185 条冻结库口径（真机）|
|PERF-02|NOT_RUN|NOT_RUN|3/3|自动部分全部通过；仍需人工/真机：真机复测|
|PERF-03|NOT_RUN|NOT_RUN|3/3|自动部分全部通过；仍需人工/真机：真机复测与文件占用检查|

## 9. 50 条性能记录

见文末附表与附件 benchmarks.csv：50 行中 18 行有本轮实测（另有第 7 节的最小化后台口径），32 行 NOT_RUN（需要冻结库、真机、GPU 或旧版同机对照）。

## 10. 已知问题、未完成项与剩余风险

1. **真实新对局自动关联（MATCH-02/03）**：NOT_RUN，需要你在真机打一局。
2. **人工与真实窗口项**：UI-01～06 走查、PLAY-01 可见画面录屏计时、PLAY-02/03/04、全屏、真实回收站、强制关闭后恢复、原生标题栏关闭与 Alt+F4，都没做。
3. **GPU 编码器**（NVENC/QSV/AMF/MF）：CI 没有 GPU，未验证；软件编码保底已验证。
4. **185 条冻结库**及 1,000/10,000 条三点计时、旧版同机导出耗时对照：缺用户冻结库，VM-01、13、32、DATA-04 为 BLOCKED。
5. **升级/降级/断电回退（VM-34）**、代理缓存配额（VM-20）：未自动化。
6. **空闲内存**比旧版多约 17 MiB（前台）、约 24 MiB（最小化后台），本轮优化尝试无效已撤回。
7. **S3 的平台差异**：Windows 上编码期间锁定源文件；Linux 没有强制锁，只能靠五处核对拒绝（测试已覆盖）。旧工程（没有记录身份）只能从素材库记录或计划时的磁盘身份核对，计划之前就被替换的外部文件无法发现。
8. **前端**：24 条 Svelte 语法弃用提示未改；前端回归使用模拟后端，界面与 Rust 的连接只由真实窗口冒烟覆盖。
9. **结构化次数**：10,000 条查询基准还没输出 metrics，性能表写「未知」。
10. 本机没有 Windows，Rust 改动在沙箱做了 Linux 测试和 Windows 交叉编译检查，最终以 CI Windows 结果为准。

## 11. 安装包与构建产物

- 安装包：[运行 52522159292](https://github.com/tanghuo1/valmoments-manager/actions/runs/52522159292) 的 artifacts → `studio-windows` → `dist/ValMoments_Studio_0.1.0_x64-setup.exe`（8,034,198 字节，SHA-256 见第 0 节，`dist/SHA256SUMS.txt` 与 `dist/evidence-manifest.json` 同包）。
- 其他产物：`ffmpeg-win`（随包 ffmpeg）、`compare`（新旧对照）、`gate-selftest`（门禁与台账自检）、`linux-test-results`、`ledger`（72 项台账、50 条性能记录、ledger.json）。
- 不发布正式 Release；`main` 仍是 v0.26。

## 12. 复测步骤（供独立审核）

所有命令在仓库副本里、用隔离配置运行；不要指向日常录像、正式数据库或现有工程。

1. 门禁与台账：`./desktop/scripts/verify.ps1 -Suite GateSelfTest`（期望 19/19、退出 0）；`python3 docs/rewrite/tools/ledger_selftest.py`（18/18）；`python3 docs/rewrite/tools/audit_gate_round2.py docs/rewrite/ledger.py out.json`（5/5）。
2. 台账重算：下载运行 52522159292 的全部 artifacts 到 `runs/`，执行 `python3 docs/rewrite/ledger.py runs out fb021a0db1fb58686d11c7f49e18049ac97e4b7a 52522159292 1 --generator <生成器提交>`，与附件逐格对比。
3. Rust：`cd desktop && cargo test -p vm-core -p vm-library -p vm-media -p vm-jobs -p vmtest`。
4. S3 单跑：`VM_FFMPEG_DIR=<ffmpeg 目录> VM_MEDIA_ONLY=s3 vmtest media <工作目录> <结果目录>`；加 `VM_S3_BASELINE=1` 得到修复前规则下的对照（期望 2 项 FAIL）。
5. 前端：`cd desktop/ui && pnpm install --frozen-lockfile && pnpm run build && node e2e/run.cjs out && node e2e/audit-offline.cjs out2`（期望 37/37、退出 0）。修复前对照：用 bb545fc1 的 `desktop/ui` 构建后设 `VM_UI_DIST` 指向它再跑同一脚本（期望 27/37、审核脚本退出 1）。
6. 完整 Windows：`-Suite Core`、`-Suite Media`（需 CI 产物 `ffmpeg-win` 放到 `desktop/ffmpeg-bin`）、`-Suite Package`、`-Suite UI`、`-Suite Bench`。
7. 真机项：`-Suite LiveMatch -TestProfile <新测试目录> -LiveMinutes 40` 后打一局，再 `-Suite LiveMatchRecheck`；GPU、冻结库、录屏计时和人工走查按 `docs/rewrite/manual-checks.md`。

## 附：50 条性能记录

完整 CSV 见附件 benchmarks.csv（新增「缺失次数」列）。下表为同一数据。

|#|场景|样本|版本|实测|失败|缺失|中位数或汇总值|判定|
|---|---|---|---|---|---|---|---|---|
|1|安装|干净环境|旧版 v0.26|1|0|0|34540275 字节 = 32.94 MiB|已记录|
|2|安装|干净环境|Rust Beta|1|0|0|8034198 字节 = 7.66 MiB|已记录|
|3|安装|干净环境|旧版 v0.26|1|0|0|119855244 字节 = 114.30 MiB|已记录|
|4|安装|干净环境|Rust Beta|1|0|0|25647962 字节 = 24.46 MiB（exe=5.47MiB，ffmpeg=18.99MiB）；系统 WebView2 另计|达标|
|5|安装|干净环境|旧版 v0.26|NOT_RUN||||NOT_RUN|
|6|安装|干净环境|Rust Beta|NOT_RUN||||NOT_RUN|
|7|冷启动|185 条冻结库|旧版 v0.26|NOT_RUN||||NOT_RUN|
|8|冷启动|185 条冻结库|Rust Beta|NOT_RUN||||NOT_RUN|
|9|热启动|185 条冻结库|旧版 v0.26|NOT_RUN||||NOT_RUN|
|10|热启动|185 条冻结库|Rust Beta|NOT_RUN||||NOT_RUN|
|11|初次建库|185 条冻结库|旧版 v0.26|NOT_RUN||||NOT_RUN|
|12|初次建库|185 条冻结库|Rust Beta|NOT_RUN||||NOT_RUN|
|13|差异扫描|1000 条实片|旧版 v0.26|NOT_RUN||||NOT_RUN|
|14|差异扫描|1000 条实片|Rust Beta|NOT_RUN||||NOT_RUN|
|15|切换视频|SSD 1080p60 H.264 原片|旧版 v0.26|NOT_RUN||||NOT_RUN|
|16|切换视频|SSD 1080p60 H.264 原片|Rust Beta|50|0|0|计划 50，收到 50，正确 50，失败 0，缺失 0，P50 40.3 ms，P95 49.0 ms|诊断达标|
|17|首次播放|SSD H.264 实片|旧版 v0.26|NOT_RUN||||NOT_RUN|
|18|首次播放|SSD H.264 实片|Rust Beta|NOT_RUN||||NOT_RUN|
|19|切换视频|SSD HEVC 实片|旧版 v0.26|NOT_RUN||||NOT_RUN|
|20|切换视频|SSD HEVC 实片|Rust Beta|NOT_RUN||||NOT_RUN|
|21|组合查询|10000 条合成索引|旧版 v0.26|NOT_RUN||||NOT_RUN|
|22|组合查询|10000 条合成索引|Rust Beta|未知|未知|未知|50 次，P50 6.64 ms，P95 10.75 ms|检索层达标|
|23|连续滚动|1000 条实片|旧版 v0.26|NOT_RUN||||NOT_RUN|
|24|连续滚动|1000 条实片|Rust Beta|NOT_RUN||||NOT_RUN|
|25|静置|185 条冻结库|旧版 v0.26|1|0|0|CPU 0.078%|已记录|
|26|静置|185 条冻结库|Rust Beta|1|0|0|样本 61 · CPU 0.135% · 平均 69.3 MiB · 峰值 76.4 MiB · 最多 8 个进程|达标（空库）|
|27|静置|185 条冻结库|旧版 v0.26|1|0|0|51.2 MiB|已记录|
|28|静置|185 条冻结库|Rust Beta|1|0|0|样本 61 · CPU 0.135% · 平均 69.3 MiB · 峰值 76.4 MiB · 最多 8 个进程|达标（空库）|
|29|单片物理拉伸|960×720 → 1280×720|旧版 v0.26|NOT_RUN||||NOT_RUN|
|30|单片物理拉伸|960×720 → 1280×720|Rust Beta|5|未知|未知|中位数 2278 ms（libx264，含成片校验）|样本足够（无旧版对照，不能判 105%）|
|31|单片物理拉伸|1440×1080 → 1920×1080|旧版 v0.26|NOT_RUN||||NOT_RUN|
|32|单片物理拉伸|1440×1080 → 1920×1080|Rust Beta|5|未知|未知|中位数 4189 ms（libx264，含成片校验）|样本足够（无旧版对照，不能判 105%）|
|33|导出资源|同一拉伸任务|旧版 v0.26|NOT_RUN||||NOT_RUN|
|34|导出资源|同一拉伸任务|Rust Beta|NOT_RUN||||NOT_RUN|
|35|缓存|1000 条实片|旧版 v0.26|NOT_RUN||||NOT_RUN|
|36|缓存|1000 条实片|Rust Beta|NOT_RUN||||NOT_RUN|
|37|代理播放|同一组代理|Rust Beta|NOT_RUN||||NOT_RUN|
|38|三段手动集锦|30 秒校准片|Rust Beta|5|未知|未知|中位数 6500 ms（5 次：6546/6489/6500/6495/6546）|样本足够（无旧版同机对照，不能判 105%）|
|39|模板集锦|18 秒击杀速剪|Rust Beta|5|未知|未知|中位数 4283 ms（5 次：4146/4880/4234/4283/4457）|样本足够（无旧版同机对照，不能判 105%）|
|40|进程退出|含取消的导出任务|Rust Beta|1|0|0|遗留 0|达标|
|41|首次可用|隔离资料|旧版 v0.26|NOT_RUN||||NOT_RUN|
|42|首次可用|隔离资料|Rust Beta|NOT_RUN||||NOT_RUN|
|43|稳态播放|隔离资料|旧版 v0.26|NOT_RUN||||NOT_RUN|
|44|稳态播放|隔离资料|Rust Beta|NOT_RUN||||NOT_RUN|
|45|压力恢复|隔离资料|旧版 v0.26|NOT_RUN||||NOT_RUN|
|46|压力恢复|隔离资料|Rust Beta|315|0|0|基线 73.0 MiB；峰值 388.1/331.3/328.8；恢复 63.5 MiB/0.093%，61.7 MiB/0.060%，59|达标|
|47|压力恢复|隔离资料|旧版 v0.26|NOT_RUN||||NOT_RUN|
|48|压力恢复|隔离资料|Rust Beta|315|0|0|基线 73.0 MiB；峰值 388.1/331.3/328.8；恢复 63.5 MiB/0.093%，61.7 MiB/0.060%，59|达标|
|49|压力恢复|隔离资料|旧版 v0.26|NOT_RUN||||NOT_RUN|
|50|压力恢复|隔离资料|Rust Beta|315|0|0|基线 73.0 MiB；峰值 388.1/331.3/328.8；恢复 63.5 MiB/0.093%，61.7 MiB/0.060%，59|达标|