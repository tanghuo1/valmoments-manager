# 第七轮批次 3（A–D 应用闭环）说明

日期 2026-12-31。基线为已推送的中间提交 `1de6395f`（W1–W6）。本批只做 A–D 中可自动化的部分；真机/硬件项登记为 BLOCKED（见文末）。发布状态维持 **HOLD**。

复核脚本：`docs/rewrite/evidence/round7/sandbox-scripts/batch3-final.sh`（Linux aarch64 沙箱，Rust 1.101.0，系统 ffmpeg 经 `VM_ALLOW_PATH_FFMPEG=1`）；日志在 `batch3/final/`，Windows 交叉检查日志在 `batch3/final/win/`（`win-check2.sh`）。

## 复核实测（2026-12-31 沙箱，batch3/final/）

| 项 | 结果 | 日志 |
|---|---|---|
| cargo fmt --check | 0 差异 | fmt.log |
| Rust 全量（vm-core/library/media/jobs/vmtest） | **running 117**：115 过、2 忽略（两项跨卷用例 `workspace::tests::review6_cross_volume_db_rollback`、`workspace::tests::w3_cross_device_store_db_rollback`，需要另一卷目录；CI Windows 不同盘时单跑）、0 失败。预期 116 + 本次新增 1 项（`thumbs::tests::quick_sar_dar_reading_ignores_trailing_fields`） | rust-test.log |
| clippy -D clippy::correctness（核心 5 包 / 全工作区 all-targets） | 均 exit 0 | clippy-core.log、clippy-workspace.log |
| 命令层 `commands::tests`（含 tests_b、tests_c） | **17/17** | cmd-test.log |
| memtrim::tests | **5/5**（Windows 另有 1 项 `d_win_trysuspend_handler_reports_hresult_and_result`，只在 CI Windows 运行） | memtrim-test.log |
| 前端 svelte-check / vite build / vitest | 0 错 0 警告 / 通过 / 3 文件 16 项（含 `resumecheck.test.ts` 4 项、`searchflow.test.ts` 10 项） | ui/ui-check.log、ui-build.log、ui-test.log |
| e2e（ui/e2e/run.cjs） | **53/53** | ui/e2e.log |
| 历史审核脚本 | independent-r4 4/4（exit 0）；independent-r3 2/3（`S4.new_path_no_id` 按设计为 false，与批次 1/2 相同）；audit-offline exit 0 | ui/independent-r*.log、ui/audit-offline.log |
| 空 ID 新脚本 null-id-recover.cjs | 4/4（reject、retry_prompt、filled、page_errors） | null-id-recover.log |
| 查找全链路基准 search-bench.cjs | 1k、10k 各 50/50 完整；输入→首屏 P50 25.9 / 27.3 ms，P95 31.5 / 39.7 ms；后端合计 P50 0.491 / 4.665 ms，P95 0.684 / 5.712 ms | search-bench.log、A/search-bench/ |
| Python 工具自测 | test_exit_residue_check.py 3/3；test_export_ab.py 4/4 | py-*.log |
| pwsh 7.7.1 解析 | verify.ps1、perf-sample.ps1、minrestore-check.ps1、foreground-ab.ps1、case-merge.ps1、case-merge.selftest.ps1 均 0 错误；case-merge 自测 22/22 | pwsh-parse.log、pwsh-case-merge.log |
| Windows 交叉 cargo check（x86_64-pc-windows-msvc，`--tests`，资源编译用 llvm-rc-zig 包装） | valmoments-studio exit 0；vm-core/library/media/jobs/vmtest exit 0（只到 check 级别，不链接、不运行） | win/win-check-studio.log、win/win-check-lib.log |

前端数字是 headless Chromium（沙箱 2 核）里的回放结果，只作诊断与回归，不能代替 Windows 真机 WebView2 的 PERF 验收。

## A 查找：request_id + 5 个前端时点 + 后端 3 段

- 做了什么：`crates/library/src/search.rs` 查询带可选 `request_id`，结果 JSON 原样带回并附 `timing`（接收、检索、序列化，同一进程单调时钟）。前端 `ui/src/lib/searchflow.ts` 每次查询分配请求号，记录提交、发请求、收结果、列表更新、首屏可见 5 个时点，按 request_id 并入后端三段，IPC = 往返时长 − 后端时长（只做时长相减，不相减不同进程的时钟）；过时回包整份丢弃，不改列表、首屏、选中、高亮和播放对象。`tools/vmtest/src/searchtrace.rs` 用与 search10k 相同的合成规则和协议查询序列跑 1k、10k 各 50 次，输出逐次 JSON 与 P50/P95；`ui/e2e/search-bench.cjs` 把这些回包交给真实前端回放，测全链路。
- 测试：`TEST.vm-library.search::tests::a_search_json_echoes_request_id_and_three_timings`、`TEST.vmtest.searchtrace::tests::a_trace_per_request_ids_segments_and_percentiles`、vitest `searchflow.test.ts`（10 项）、e2e `A.stale_search_keeps_selection_and_player`、`A.request_timeline_merged_by_id`。
- 证据：`A/searchtrace/search-trace-backend.json`（逐次三段 + 分位数）、`A/search-bench/`（全链路逐次与汇总）。完整回包 `search-trace-responses-{1k,10k}.json` 原始约 1.0 / 1.4 MB，已改存 gzip（`*.json.gz`，49 KB / 73 KB）；search-bench.cjs 两种都认。**可原样重生成**：`cargo run --release -p vmtest -- searchtrace <目录>`（数据由固定规则生成，无随机数）。
- 兼容：旧前端不发 request_id 时结果里不出现该字段、只按序号判定（单测覆盖）；旧后端不回 request_id 时前端也只按序号判定。

## B 工作台贯通矩阵 + 击杀速剪补选 + 空 ID 新脚本

- 做了什么：`src-tauri/src/commands_tests_b.rs` 用同一组测试工程（A 已保存且第 1 段锁定、同 ID 外改版 A′、异 ID 版、先后两份草稿）走与界面相同的命令函数，贯通 打开 → 崩溃重启 → 直接恢复 → 保存 → 再崩溃 → 外部改盘 → 来源冲突 → 稍后处理 → 重启后从待恢复列表重开 → 查看草稿（只能另存）→ 另存 → 异 ID 文件 → 归档失败只读 → 重试归档，共 13 步；每步记录工程、来源、revision、片段顺序、锁定、提示和按界面规则应可点的按钮。规范化后的记录即前端夹具 `ui/e2e/fixtures/b-matrix.json`，e2e 把每一步视图交给真实前端构建渲染并逐项核对；Rust 测试反过来把重新生成的记录与已提交夹具比对，两端任何一边变了都会失败。击杀速剪：素材不足时补选、锁定段不被改动、批量失败不改动项目、撤销重做后重开。新脚本 `ui/e2e/null-id-recover.cjs`：空 ID 拒绝播放/入出点/导出 → 再次空 ID 提示重试且不报成功 → 补齐后播放与导出恢复；r3 空 ID 脚本保留作历史对照。
- 本次复核修的问题：首次跑 e2e `B.workbench_matrix_buttons` 失败 13/13 步——每步前端都多出一块「确认来源 / 重新选择…」提示。根因在测试的期望模型 `expect_ui()`：它漏了 Workbench.svelte 的「来源未核对」提示块（后端 `unverified` ∪ 时间线用到却无 clip_id/ident 的素材，每份一行两个按钮，排在恢复提示之后）；而这组测试工程的素材本来就不在库里（`unverified = [a,b,c]`，导出按钮期望早已是不可点）。修法：`expect_ui()` 按同一规则补上该提示块（期望更完整、更严，未放松任何比较），用 `VM_B_FIXTURE_OUT` 重新生成夹具。新旧夹具逐行对比：13 步只有 `expect_ui.banners` 多出该块，`view` 的差异只有 4 处草稿文件名里的时间戳；revision、片段、锁定、提示种类、按钮可点状态全部不变。之后 Rust 比对 2/2、e2e 53/53。
- 测试：`TEST.valmoments-studio.commands::tests_b::cmd_b_workbench_flow_matrix`、`...tests_b::cmd_b_kills_template_insufficient_supplement_lock_batch_undo_reopen`、e2e `B.workbench_matrix_buttons`、`E2E.null_id_recover`（verify.ps1 UI 组）。
- 证据：`B/b-workbench-matrix.json`、`B/b-kills-template.json`、`final/ui/e2e/b1-workbench-matrix.json`、`final/ui/null-id/null-id-recover.json`。
- 夹具更新流程：命令层行为有意改变时，`VM_B_FIXTURE_OUT=desktop/ui/e2e/fixtures/b-matrix.json cargo test -p valmoments-studio --bin valmoments-studio -- tests_b::cmd_b_workbench_flow_matrix` 重新生成，再跑一次不带该变量的比对与 e2e，并在说明里写清差异。

## C 应用级导出链路

- 做了什么：`src-tauri/src/jobstore.rs`（任务持久化与重启恢复从 main.rs 抽出，测试与产品走同一套代码）；`src-tauri/src/commands_tests_c.rs` 走 选片 → 持久化队列 → 工作线程 → 成片校验 → 原子发布 → 历史 → 重启/重开，记录 project_id、revision、job_id、plan_id、request_id、源身份、编码参数、耗时、输出摘要（SHA-256）。帧数：手动 30 s 1,800 帧（第 600、1,140 帧换段，解码核对）、模板 18 s 1,080 帧、变体 29 s 1,740 帧、两组 10 s 各 600 帧；5 个任务全部成功，5 份成片都登记为导出（`registered = 5`），重启后历史仍 5 条且成片摘要不变。画幅矩阵：4:3、16:10、原生 16:9、旋转、非方形像素 × 原比例、留边、真实拉伸、快速 SAR，共 20 行，逐行解码核对四角与中心像素。异常：选片后、计划后入队前、排队中、编码中换片，取消，同名，文件占用，磁盘满，重启重试，恢复副本后重试（10 种）。
- 本次复核修的问题：旋转源的快速 SAR 读数多一个逗号（`16:9,`，ffprobe csv 对带旋转附加数据的流多输出字段），旧逻辑因此「安全拒绝但原因错」。修法（`crates/media/src/thumbs.rs`）：① 写出前先探测，源带旋转一律拒绝，原因写「源视频带 N° 旋转，快速改比例不处理旋转，请改用真实拉伸」，不留文件；② 显示比读数只取首行首字段。新增单测 `thumbs::tests::quick_sar_dar_reading_ignores_trailing_fields`；`cmd_c_aspect_matrix_original_contain_stretch_quicksar` 加严：旋转源必须按「旋转」原因拒绝。复核结果：rot90 行 `Err: 源视频带 270° 旋转…`，其余 4 行 `Ok 16:9`，fails 为空。（快速 SAR 目前只在库层，应用未接入入口，矩阵里如实标「library（应用未接入）」。）
- 测试：`TEST.valmoments-studio.commands::tests_c::cmd_c_export_chain_frames_history_restart_reopen`、`...tests_c::cmd_c_aspect_matrix_original_contain_stretch_quicksar`、`...tests_c::cmd_c_export_exceptions_swap_cancel_samename_busy_diskfull_restart_retry`。
- 证据：`C/c-export-chain.json`、`C/c-aspect-matrix.json`、`C/c-export-exceptions.json`。
- 工具：`desktop/scripts/export_ab.py`（编码器分列 cpu/nvenc/qsv/amf + 新旧版同机交替 ≥5 对，判 105% 门槛；只能试编码的列不算完成）。自测 4/4：不等价输出判失败、不足 5 对判失败、无硬件时 GPU 列 BLOCKED。

## D 资源：最小化挂起可靠性 + 前台内存对照工具

- 做了什么：`src-tauri/src/memtrim.rs` 改为状态机 + 逐步记录：派发到界面线程、SetIsVisible、取 CoreWebView2、转换接口、发起 TrySuspend、TrySuspend 回调的 HRESULT 与是否挂起，每步一条事件（内存环形 128 条 + 计数；设 `VM_MEMTRIM_LOG=<文件>` 时另追加 JSONL）。恢复可见失败时保留「待恢复」，下一次窗口事件再试。前端 `ui/src/lib/resumecheck.ts` 在隐藏前/恢复后比较滚动、选区、声音、暂停位置、草稿、队列，计恢复到可交互耗时，回报后端（`report_resume`）。真机脚本 `scripts/minrestore-check.ps1`（1/5/15/30/60 秒与长时、快速连续，idle/edit/play/export 场景）、`scripts/foreground-ab.ps1`（前台常驻内存每次一项、基线与改动交替 ≥5 对）、`scripts/exit_residue_check.py`（退出 10 秒后无残留进程）。
- 测试：`TEST.valmoments-studio.memtrim::tests::d_every_call_and_async_result_recorded`、`d_failures_recorded_and_show_retried_on_next_event`、`d_suspend_rejected_and_sync_failure_recorded`、`d_rollback_switch_and_rapid_toggle`、`d_log_file_and_ring_cap`（Linux 5/5），Windows 另加 `d_win_trysuspend_handler_reports_hresult_and_result`；vitest `resumecheck.test.ts` 4 项；e2e `D.resume_state_preserved`、`D.resume_rapid_toggle_workbench_dirty`；`test_exit_residue_check.py` 3/3。
- 批次 3 代理留下的 memtrim 期望值修改、C 的「已登记成片 = 5」断言与 `div_ceil` 改写，本次均已重跑通过（memtrim 5/5、命令层 17/17）。

## Clippy 治理（全工作区 `--all-targets`，按目标去重计数）

| 包 | 治理前 | 治理后 |
|---|---|---|
| vm-core | 7 | 4 |
| vm-library（lib + 仅测试） | 18 | 9 |
| vm-jobs | 2 | 1 |
| vm-media | 2 | 0 |
| vmtest | 15 | 5 |
| valmoments-studio（bin + 仅测试） | 38 | 2 |
| **合计** | **82** | **21** |

- 只用 `cargo clippy --fix` 自动修正 9 类机械性 lint（needless_borrow、unnecessary_map_or、cloned_ref_to_slice_refs、precedence、redundant_closure、doc_lazy_continuation、manual_div_ceil、manual_is_multiple_of、bool_assert_comparison），据 fix 日志共 56 处，涉及 18 个文件（commands.rs 27、calib.rs 5、fileops.rs 4、template.rs 3、media.rs 3、verify.rs 2，其余各 1）。改后已编译并跑全部测试（上表）。
- 剩余 21 条为结构性建议（very_complex_type 6、chunks_exact 常量 4、large_enum_variant 2、doc 缩进 2、should_implement_trait 4（Rational 的 add/sub/mul/div）、manual_repeat_n、explicit_counter_loop、manual_contains 各 1），按模块逐项处理，不做批量改写。`clippy::correctness` 0 条。

## 本次复核还改了什么

- `cargo fmt --all`：批次 3 代码与 Clippy 修正后的格式差异（commands.rs、commands_tests_b/c.rs、main.rs、memtrim.rs、vmtest main.rs/searchtrace.rs），仅格式。
- CI 52897180659 的两处修复（ffmpeg `pipe:` 协议、verify.ps1 同 ID 合并）见 `../ci-52897180659-notes.md`。

## BLOCKED（不能在沙箱/CI 虚拟机完成，如实登记）

| 项 | 条件 | 解阻方法 |
|---|---|---|
| 185 条冻结快照 | 需要用户真实库的冻结副本（规则禁止读用户素材） | 用户在隔离机导出只读快照（去标识），按 `vmtest searchtrace` 同协议回放 |
| MATCH-02 / MATCH-03 | 需要真机新录像与获准的独立测试资料目录 | `verify.ps1 -Suite LiveMatch -TestProfile <目录>`，旧版先手动退出 |
| GPU NVENC / QSV / AMF | 需要对应硬件与驱动；只能试编码不算完成 | 在有该 GPU 的机器上 `export_ab.py --encoders nvenc,qsv,amf --pairs 5` |
| 新旧版同机交替 5 对（105% 门槛） | 需要同一台 Windows 机器上新旧两个发布构建 | `export_ab.py --old <旧版模板> --new <新版模板> --pairs 5` |
| 前台常驻内存真机 | 需要 Windows 真机 WebView2、可见窗口 | `foreground-ab.ps1` 每次一项、交替 ≥5 对；配合 `minrestore-check.ps1` 记录首个可操作时间 |
| 最小化还原真机计时 | 同上 | `minrestore-check.ps1 -Scenario idle/edit/play/export -LongSeconds 600` |

## 兼容与回退

- 最小化挂起：`VM_HIDDEN_SUSPEND=0` 关闭（不调用任何系统接口、不记录），单测 `d_rollback_switch_and_rapid_toggle` 覆盖；`VM_MEMTRIM_LOG` 不设时不写文件。
- 查找：request_id 为可选字段，新旧前后端任意组合都按序号退回旧判定。
- 导出：jobstore 只是把 main.rs 里的持久化代码抽出，表结构不变；快速 SAR 对旋转源从「拒绝（原因错）」变为「拒绝（原因对）」，非旋转源行为不变。
- 测试/工具只进仓库脚本与测试代码，不进安装包和启动路径；没有新增依赖。
- 回退：本批改动可按文件回退到 `1de6395f`；夹具 `b-matrix.json` 与 `commands_tests_b.rs` 必须一起回退。
