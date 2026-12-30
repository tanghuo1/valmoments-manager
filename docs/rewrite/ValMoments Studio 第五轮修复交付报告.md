# ValMoments Studio 第五轮修复交付报告

日期：2026-12-30　分支：`rust-rewrite`　结论：**HOLD**（内部测试版，不替换 v0.26，不正式发布）

## 1. 版本与构建

| 项 | 值 |
|---|---|
| 对齐基线 | 受测 d0b977a89344875e9d093db5b2272f42c64a3f26，文档 072472fb2fef76444ac9ea40c0c65b3ffac2b72b（分支头，开工时无他人提交） |
| 本轮受测代码提交 | **7fd065c51c9d045452326410c74aee6439dc1bc2** |
| Actions | https://github.com/tanghuo1/valmoments-manager/actions/runs/52709372375 ，run_attempt=1，6 个作业全部 success |
| 文档提交 | 本报告与 CI 证据副本所在提交（只改 `docs/`） |
| 安装包 | `ValMoments_Studio_0.1.0_x64-setup.exe`，8,049,077 字节（7.68 MiB），SHA-256 `4b025639b799ee037d4a23ee07df4494e0d466baa822eed4abf9dc9043331e56`，产物 `studio-windows/dist` |
| 证据清单 | 5 份清单共 357 个已验证文件；evidence_problems、manifest_problems 均为空 |
| 台账 | 本机用同一提交、run、attempt 复算，`acceptance.csv`、`benchmarks.csv` 与 CI ledger 产物逐字节一致 |
| 证据 | `docs/rewrite/evidence/round5/`（before / after / ci-52709372375）；审核包副本 `docs/rewrite/review-round4/` |

## 2. 总体结论

- 72 项：PASS 13、NOT_RUN 46、BLOCKED 5、DEFERRED 8、FAIL 0。50 行性能表：18 行有结果、32 行 NOT_RUN。顶层状态与上轮相同。新增用例只补 U1～U5 的缺口，不替代真机、冻结库、GPU 与安装升级验收。
- U1、U2（发布阻断）：用真实临时目录、SQLite 和每步重建的状态（新的草稿目录对象和数据库连接），走应用命令实际调用的同一入口，证明在自动化范围内风险已排除。修前代码在同样条件下能复现失败。
- 审核随包脚本：independent-r4 修前 2/4、修后 4/4；audit-paths4 修前 2/5、修后 5/5（本机与 CI 一致）。independent-r3 原样运行时仍为 2/3：空 ID 那条要求打开视频，新版按设计禁止播放。CI 中另加断言：该场景不得发出 open_clip。
- 仍为 HOLD：真机 MATCH-02/03、UI/PLAY 人工项、GPU、冻结库、安装升级与回退都未做；空闲内存仍高于 v0.26。

## 3. U1～U5 逐项

### U1 · P0 · 重启后直接恢复旧版本可能覆盖更新的会话

- **修前**：把 d0b977a8 commands.rs 中 reopen_pending 与 resolve_recovery 的逻辑原样搬进测试（`evidence/round5/before/u1u2_before.rs`），用真实临时目录和 SQLite 运行。过程：保存 A，B 归档后选「稍后处理」，编辑成 C 并自动保存，崩溃；重启后直接选 B 恢复。结果：C 被 B 覆盖，恢复列表里也没有 C（`rust-u1u2u3-before.log`，FAILED）。
- **根因**：从恢复列表直接进入时，以 A 新建了一个「干净」会话，跳过了打开前对磁盘会话草稿的检查；恢复时只按内存里有没有修改来决定是否保护，看不到磁盘上的 C。
- **修复**：新增 `crates/library/src/workspace.rs`，打开和恢复的规则只写在这里，src-tauri 的命令只调用它：
  - `guard_session` 统一做打开前检查。普通打开、直接进入待恢复副本、打开会话草稿都走这一步。磁盘草稿和基准内容不同，或者读不了、已损坏、是新格式，就原样移到待恢复区；移不动则把工程设为只读。判断只比内容，不看修改时间。
  - `DraftStore::restore_pending` 写入 B 之前分两步保全。第一步，磁盘上有不是本会话写的、和内存与 B 都不同、也还没有同内容副本的草稿，就先移走。第二步，内存里有新编辑 D 时另存一份，同内容已有副本则跳过。写 B 失败时，删掉刚另存的副本，把移走的磁盘草稿放回原处。
  - 所有工程操作都在同一把工程锁下执行，按工程 ID 串行。恢复前核对修订号，写入成功后才替换内存和清理已用掉的待恢复键。重复点击不会新增文件。
- **修后**：4 个 Rust 用例（CI Core 88/88）。
  - `u1_restart_pick_older_directly_keeps_newer_session`：直接选 B。恢复后会话草稿是 B，C 恰好一份，A 文件的校验值不变。再次重启后，C 的片段 ID、入出点和顺序都一致。重复点击文件清单不变，用过的键不能再进入。
  - `u1_open_a_first_then_pick_b_and_restore_c_first`：先开 A 再选 B；另一入口对照为先恢复 C，此时 B 仍在列表里。
  - `u1_unsaved_project_same_mtime_and_write_failure`：从未保存过的工程，C 的修改时间设成和 B 相同也照样保全。写入失败（注入）时文件清单和内存都不变。重试成功，不产生重复副本。
  - `u1_memory_edit_d_and_disk_c_both_kept`：内存里有 D，磁盘上另有 C。C 和 D 各保留一份，按内容去重。
- **回滚**：还原 workspace.rs，以及 commands.rs 中 open_project、reopen_pending、resolve_recovery、open_autosave 四处调用。
- **限制**：测试没有经过 Tauri 进程本身。它调用的是命令层委托的同一函数，命令层只负责参数和错误码转换。「保存中断」用写失败注入模拟，没有在真实断电下测。

### U2 · P0 · 归档失败后只读保护可从保存或重连绕过

- **修前**：independent-r4 的 archive_failed 场景，保存按钮可点，Ctrl+S 发出 save_project（before/independent-r4/observed.json）。后端（搬自 d0b977a8 save_project_inner）不看只读就写入，还清除只读（u2_before 测试 FAILED）。
- **修复**：只读原因统一为 `ReadOnly::ArchiveFailed`，后端统一检查写入许可，拒绝时返回 `READ_ONLY` 和原因。覆盖的入口：apply_edit（含批量）、add_to_project、replace_segment、撤销、重做、save_project（原路径和同一 ID 的任何其他路径）、自动保存、reconnect_media（在探测和登记素材库之前）、resolve_recovery(restore)。只读时只能「重试归档」（retry_archive，成功后解除只读，转成普通的恢复选择），或「另存为新工程」（新 ID、新路径，原工程及其只读状态不变）。界面上，保存、Ctrl+S、撤销重做、Delete、属性操作和重连都禁用或提示同一原因，顶部固定显示「重试归档 / 另存为新工程」。
- **修后**：`u2_archive_failure_blocks_every_write_path` 把归档目录设成写不进，会话目录和原工程保持可写，然后逐项验证：保存到原路径和别名路径、自动保存、恢复、重试归档都失败；文件清单和 projects 表行数不变，只读状态不解除；另存副本成功且原件不变；修好后重试归档，C 进入恢复列表，之后可以正常编辑和保存。另有对照 `u2_newer_version_and_writable_control`：高版本工程不打开、文件不变，普通工程可以正常写入。界面用例 `E2E.U2.read_only_blocks_writes` 通过，independent-r4 archive_failed 由 false 变为 true。
- **限制**：Windows 真实目录权限（ACL）没有实测，用的是同路径的归档失败注入。关闭窗口时选「保存」，会走同一个 save_project，后端会拒绝，这一路径只在模拟层验证过。

### U3 · P1 · 缺少可信来源的素材仍能进入导出

- **修前**：independent-r4 no_clip_id 场景按顺序发出了 reconnect_media 和 plan_export。后端（d0b977a8 的 export_guards）在没有引用身份、也没有库记录时，会退而取磁盘上当前的文件。测试里同路径放的是 B，结果 B 被当作原件，核对通过（u3_before FAILED）。
- **修复**：`identity::trusted_guards` 只认两种来源：工程引用里记录的身份（便携工程），或素材库里的记录。两者都没有，就把素材列入待核对清单。plan_export 返回 `SOURCE_UNVERIFIED` 并带上清单，不再生成计划。入队、开始读取、发布前的三道核对保持不变。ProjectView 新增 `unverified` 字段，界面据此禁用导出，并列出待核对的素材，每条带「确认来源 / 重新选择…」。用户确认后，后端只登记所选的那一个文件并保存它的身份。T2 的四项重试保护保留不变（CI 媒体套件 57/57）。
- **修后**：`u3_six_source_groups` 覆盖六组情况。A 和 B 同路径、同大小、内容不同，代表同编码参数、不同画面条码。
  1. 库内正常：可导出。
  2. 库外文件正确登记：可导出。
  3. 空 ID：列入待核对。
  4. 同名但未扫描、已换片：拒绝。
  5. 空库迁移来的旧工程：待核对；用户确认后可规划，保存重开后身份仍在。
  6. 带有效身份的便携工程：兼容可导出，换片后拒绝。

  界面用例 `E2E.U3.unverified_blocks_export` 通过，independent-r4 no_clip_id 由 false 变为 true。
- **限制**：波形、I/O、成片条码在真实应用里的联动这一轮没有逐项复核。登记成功后预览走的是原有的 open_clip 路径。

### U4 · P1 · 必需附件按文件名查找，内容未绑定

- **修前**：用 d0b977a8 的 ledger.py 跑 audit-paths4，other_subdir、prefix_sibling、empty_json 三个场景都没被拦下（before/attachment-binding.json，退出 1）。
- **修复**：
  - `ledger.py` 按相对于 summary 所在目录的**精确路径**绑定附件，不再按文件名到子目录或兄弟目录里找。合法的嵌套路径要显式列出：verify.ps1 现在写入相对运行目录的路径，例如 `e2e/e2e-results.json`；旧产物用 LEGACY_NESTED 映射。
  - 附件必须和 summary 来自同一份清单、同一 run、同一 attempt、同一 job。
  - 内容校验：用例列表不能为空；套件名要一致；本用例编号必须出现且只出现一次；附件里的状态不能和摘要的 PASS 矛盾；PLAY 和内存类附件必须有逐次样本；core.test.log 必须有该测试通过的那一行。
  - 空日志只在同一运行、已验证的 commands.txt 里这一步记为 exit=0 时才认可。verify.ps1 现在给每份日志末尾写上命令和退出码。
  - 出问题的用例失去通过资格，台账退出 3。
- **修后**：
  - audit-paths4 5/5、audit-ledger3 四组断言、audit-gate 5/5，本机和 CI 都通过。
  - 台账自检从 29 项增加到 45 项全部通过。新增的 16 项覆盖：媒体错目录、空列表、错套件、缺编号、重复、摘要 PASS 但附件 FAIL；界面错位置；性能空样本；安装空采样；日志缺测试；空日志有、无命令记录。每类都有正反对照。
  - 用新生成器重算 d0b977a8 的原始产物，72 项和 50 行与原表逐字节一致。

### U5 · P1 · 原始播放与压力样本交叉校验

- **修前**：用 d0b977a8 的 vmtest analyze-bench 判定 10 种新注入，全部 0 FAIL（before/u5-injections.log）。
- **修复**（`tools/vmtest/src/bench.rs`）：
  - PLAY：逐条核对画面码的帧号（目标帧取自配置，默认 0）、素材 ID 必须存在、文件名和预期码一致。所有记录里素材 ID 和画面码必须一一对应。
  - 切换：clip_id 和 opened 都要有且相等，(clip_id, 预期码) 要和 PLAY 的映射一致，ok=true 本身不再算数。
  - 阶段时刻：不能重复，顺序要对，窗口不能重叠。压力结束到恢复采样的静置时间要在 55～75 秒之间（协议规定 60 秒）。
  - 采样窗口：同一时刻出现多条样本时判为不合格。
  - 计数：单位仍按切换、取消、恢复、压力分开，某一轮恢复无效只扣对应的窗口。
- **修后**：10 种注入（play_frame_8、play_clip_swapped、switch_opened_wrong、switch_mapping_shift、switch_missing_opened、switch_missing_clip_id、reuse_recovery_window、truncate_peak_half、dense_duplicate_times、duplicate_mark）全部判失败，CI 门禁自检 40/40。本轮 CI 的真实数据在新判定下通过：PLAY 50/50，P50 27.5 ms、P95 31.8 ms；切换 300、取消 15、恢复 3 轮，都没有问题。

## 4. A～D 完善结果（本轮 CI，同一 windows-latest 虚拟机）

| 方向 | 完成 | 未完成与原因 |
|---|---|---|
| A 检索 | 1k 和 10k 两个合成索引各跑同一组 50 次查询：1k P50 0.49 ms、P95 0.59 ms；10k P50 4.91 ms、P95 8.67 ms（只计检索层） | 按 request_id 记录「提交 → IPC → 首屏」的界面计时、快速连续输入时的过时结果，本轮未做；冻结库与「三杀 芮娜」需要授权副本，仍受阻 |
| B 草稿与工作台 | U1、U2、U3 都用真实文件流程补测；交互回归 42/42 | 替换后撤销/重做再保存重开的原生流程、击杀速剪锁定与补选、UI/PLAY 专用机验收未做 |
| C 导出 | 媒体套件 57/57，T2 的四项保持通过 | 应用内「选择 → 计划 → 入队 → 发布」的全链独立复核、双播放器回看、GPU、旧版同机 105% 对照未做 |
| D 轻量 | 新增按进程类型的内存分解 | 单变量内存实验每项要交替测 5 组，本轮先做 P0，未做 |

| compare（空库，各 3 次） | v0.26 | Rust 7fd065c5 |
|---|---:|---:|
| 安装包 | 32.94 MiB | 7.68 MiB |
| 安装目录 | 114.30 MiB | 24.49 MiB |
| 窗口出现中位数 | 1196 ms | 73 ms |
| 前台私有工作集均值 | 51.3 MiB | 66.0 MiB |
| 最小化均值 | 29.3 MiB | 50.8 MiB |
| 还原后 20 秒均值 | 17.6 MiB | 46.4 MiB |
| 前台空闲 CPU | 0.026% | 0.137% |

Rust 版前台内存分解（MiB）：主进程 3.8、WebView2 浏览器 24.1、渲染 17.6、GPU 8.4、工具 8.5、crashpad 1.9。多出来的内存基本在 WebView2。窗口出现时间不等于可以操作。PERF-02：基线 74.3 MiB；三轮峰值 370.1、325.8、327.6 MiB；三轮恢复后 65.2、61.6、60.6 MiB，CPU 0.073%、0.066%、0.106%。

## 5. 新增用例与 72 项映射

| 新增用例 | 映射 |
|---|---|
| TEST.vm-library.workspace::tests::u1_*（4）、u2_*（2）、E2E.U2.read_only_blocks_writes、E2E.audit_independent_r4 | VM-25 |
| TEST.vm-library.identity::u3_tests::u3_six_source_groups、E2E.U3.unverified_blocks_export | VM-19、VM-23 |
| GATE.inject_*（新增 10 项） | PLAY-01、PERF-02、VM-33（判定机制） |
| LEDGER.u4_*（16）、AUDIT_LEDGER3.*、audit-paths4 | 台账机制自检，不计入产品通过 |

## 6. 复跑方法

1. `cargo test --locked -p vm-library`（第六轮更正：原写法 `cargo test -p vm-library workspace identity drafts` 会因多余参数退出 1）。修前对照：把 `evidence/round5/before/u1u2_before.rs` 放进 d0b977a8 的 `crates/library/tests/` 运行，三项应失败。
2. 在 `desktop/ui` 下：`node e2e/run.cjs out`（42/42）、`node e2e/independent-r4.cjs out4`（4/4）、`node e2e/independent-r3.cjs out3`（2/3，空 ID 按设计为 false）、`node e2e/audit-offline.cjs ao`。
3. `python docs/rewrite/tools/audit_paths4.py docs/rewrite <产物目录> binding.json`（5/5），以及 audit-ledger3 / check_audit_ledger3、`ledger_selftest.py`（45/45）、audit-gate。
4. `vmtest bench-fixture <目录> <注入名>` 加 `vmtest analyze-bench`，10 种新注入都应判失败。
5. 台账复算：`python docs/rewrite/ledger.py artifacts out 7fd065c51c9d045452326410c74aee6439dc1bc2 52709372375 1`。

## 7. 剩余限制与下一轮优先

- 下一轮优先：界面检索端到端计时（A）；替换、撤销重做后保存重开的原生流程和击杀速剪补选（B）；应用内导出全链与双播放器复核（C）；WebView2 渲染进程的单变量内存实验（D）。
- 需要专用环境或授权：MATCH-02/03 真机新对局；UI-01～06 与 PLAY-01～04 专用机录屏计时；NVENC/QSV/AMF；185 条冻结库；VM-34 隔离快照（安装、升级、降级、卸载、断电）；旧版同机导出基线。
- E（VM-37～44）继续延期。

发布判断：U1、U2 在自动化范围内已排除，台账不会再错签，但关键真机验收不足，继续 **HOLD**。
