# ValMoments Studio 第七轮修复交付报告

日期 2027-01-01（CST）。分支 `rust-rewrite`。发布结论：**HOLD**。

**结论先说**：W1～W5 数据保护与 W6 证据校验已按第六轮审核包修复，修前失败、修后通过的证据齐全；A～D 中可自动化的部分已进入 CI。但最终受测提交 `a5f9a22a` 的 CI 不是全绿，且验收大部分仍需真机，因此维持 HOLD，不建议在唯一真实工程上试用。理由：

1. **linux-tests 失败**：最终 run 52991536782 的 linux-tests 中，第六轮历史用例 `vm-library reconnect::tests::v2_scan_replace_rolls_back_as_a_unit` 失败（69 过 1 败 2 忽略）。沙箱 ext4 回环盘上已稳定复现：根因是 ext4 立刻复用 inode，加上「录像中」状态下扫描不看内容签名（§9）。修复循环已用满 2 次，本轮未修。这个用例是 DATA-03、DATA-06 的必过子项；台账只读 Windows Core（Windows 上该用例通过），所以两项在台账中仍记 PASS，但 Linux 上同一用例失败，这两项应按「有风险」看待（审核方原本也建议重开 DATA-03/06 风险）。
2. **人工与真机项**：UI 7 项、Bench 2 项人工 NOT_RUN；MATCH-02/03、UI-01～06、PLAY-01～04、GPU 编码、185 条冻结库、VM-34 安装/升级/回退、新旧版同机 105% 对照都没有做。
3. **BLOCKED 5 项**：VM-01、VM-13、VM-32、VM-34、DATA-04（条件与解阻办法见 §4 与 acceptance.csv「缺测或失败原因」列）。
4. **新测试没有进台账**：第七轮新增的 W1～W6、A～D 测试和随包 `review6_` 反例（Windows Core 49 项、E2E 9 项）都已在 CI 中跑过并通过，但都没有映射到 `ledger-map.json` 的必过子项，所以 72 项状态与第六轮完全相同（PASS 13 / NOT_RUN 46 / BLOCKED 5 / DEFERRED 8 / FAIL 0）。这不表示本轮没有进展，只表示台账还没有计入这些测试。
5. CI 全绿本来也不等于验收完成；本轮连 CI 全绿都没有达到。

## 1. 版本与运行

| 项 | 值 |
|---|---|
| 受测代码提交 | `a5f9a22a`（`a5f9a22a5b7233887df7872749efd11394213188`，父 `0bb5f671`），https://github.com/tanghuo1/valmoments-manager/commit/a5f9a22a5b7233887df7872749efd11394213188 |
| GitHub Actions | run `52991536782`，第 1 次尝试，https://github.com/tanghuo1/valmoments-manager/actions/runs/52991536782 。ffmpeg、gate-selftest、windows、compare、ledger 成功；**linux-tests 失败**（2026-12-31 23:33 至 2027-01-01 00:36 CST，各作业时刻见 `evidence/round7/ci-52991536782/jobs.json`） |
| 安装包 | `ValMoments_Studio_0.1.0_x64-setup.exe`，8,099,224 字节（7.72 MiB），SHA-256 `885e3aafc14855f90a74c29fe9f4a88acd01442731ff32e7625aaa250f4e2284`（studio-windows 产物 `dist/SHA256SUMS.txt`，本地下载后用 sha256sum 复核一致；只作测试，不是正式发布） |
| CI 产物 | studio-windows、compare、ledger、linux-test-results、gate-selftest、ffmpeg-win 六个（ID、大小与摘要见 `evidence/round7/ci-52991536782/artifacts.json`，按 GitHub 默认 90 天保留） |
| 中间提交 | `1de6395f`（run 52897180659）、`2efcb27d`（run 52981441908）、`0bb5f671`（run 52986335074），见 §2 |
| 修前基线 | 第六轮受测 `99cb3e9aeed7c61c273b6c1f9bab89b9c0ed802e`（独立副本）；第六轮文档提交 `d9ec311b` |
| 文档提交 | 本报告所在提交（只改 docs/rewrite 下的报告、进度、两张表与 evidence/round7，见提交说明） |

执行环境：Linux aarch64 沙箱（Rust 1.101.0、zig 交叉检查、系统 ffmpeg、headless Chromium），以及 GitHub Actions 的 Windows MSVC（命令层、原生媒体、打包、UI、Bench、对照）和 ubuntu（linux-tests、台账）。Windows 桌面命令层只能在 CI 上实际运行。

## 2. 本轮 CI 与修复循环

本轮共 4 次代码 CI（均为 attempt 1）。前两次（1de6395f、2efcb27d）属于批次 1～3 的推送；收尾阶段做了 2 次修复循环（上限 2 次），第 2 次之后不再改代码。

| run | 提交 | ffmpeg | linux-tests | gate-selftest | windows | compare | ledger | 说明 |
|---|---|---|---|---|---|---|---|---|
| [52897180659](https://github.com/tanghuo1/valmoments-manager/actions/runs/52897180659) | `1de6395f` | success | success | success | **failure** | success | success | 命令层 `cmd_w5_two_decodable_videos…` 在 Windows 失败（随包 ffmpeg 不认 `-`/fd:）；verify.ps1 同 ID 重复记录。2efcb27d 修复（见 `evidence/round7/ci-52897180659-notes.md`） |
| [52981441908](https://github.com/tanghuo1/valmoments-manager/actions/runs/52981441908) | `2efcb27d` | success | success | success | **failure** | success | success | Core：`tests_b` 1 项 + `tests_c` 3 项失败 → 修复循环 1 |
| [52986335074](https://github.com/tanghuo1/valmoments-manager/actions/runs/52986335074) | `0bb5f671` | success | success | success | **failure** | success | success | Core：`tests_c` 1 项失败 → 修复循环 2 |
| [52991536782](https://github.com/tanghuo1/valmoments-manager/actions/runs/52991536782) | `a5f9a22a` | success | **failure** | success | success | success | success | 最终受测；linux-tests 一项历史用例失败（ext4 inode 复用，见 §9），未再修 |

### 修复循环 1（run 52981441908 → 提交 0bb5f671）

- **失败**：`commands::tests_b::cmd_b_kills_template_insufficient_supplement_lock_batch_undo_reopen`、`tests_c::cmd_c_aspect_matrix_original_contain_stretch_quicksar`、`tests_c::cmd_c_export_chain_frames_history_restart_reopen`、`tests_c::cmd_c_export_exceptions_swap_cancel_samename_busy_diskfull_restart_retry`（Core PASS 148 / FAIL 5，其中 1 条是汇总项 `CORE.cargo_test`）。CI 原文：`Error opening input file color=c=0x606060:s=320x180:r=60:d=10. Error opening input files: Invalid argument`，四项都在 `commands_tests_c.rs:51`（`gen_src` 的 `assert!(st.success(), "生成合成片失败")`）。
- **根因**：批次 3 的测试辅助 `gen_src` 用 `-f lavfi -i color=…` 生成合成片；随包 ffmpeg n7.1.1（`tools/ffmpeg/build_ffmpeg_win.sh`）为轻量 `--disable-everything`，没有 lavfi 输入设备，也没有 `color` 源滤镜。沙箱与 linux-tests 用系统 ffmpeg（功能齐全），所以只在 Windows 暴露——与 run 52897180659 的 `-`/fd: 问题同类。
- **修法（不改断言、不重建 ffmpeg）**：`gen_src` 改为 rawvideo `pipe:0` 输入（与已在 Windows 通过的 `commands.rs::gen_marked_video` 相同做法），亮度按 lavfi color 源的 BT.601 有限范围换算 `Y = 16 + gray×219/255`，帧标与原先一致；同根因的 `scripts/export_ab.py::try_encode`（真机判 GPU 编码器可用性时用随包 ffmpeg 试编码）也改为 rawvideo 管道输入，否则真机会把所有编码器误判为不可用。全文复查：其余 `lavfi` 只在沙箱自测 `scripts/test_export_ab.py`（用系统 ffmpeg 生成样本，不进 CI Windows）。
- **本地复现与复测**：写了一个模拟随包 ffmpeg 限制的严格包装（`evidence/round7/ci-fix/ffstrict-ffmpeg.py`：拒绝 lavfi、拒绝 `-`/fd: 作输入输出，其余转交系统 ffmpeg），`VM_FFMPEG_DIR` 指向它。修前 `commands::tests_`：running 5，1 过 4 失败，失败项与 CI 完全相同（`ci-fix/cmd-strict-pre.log`）；修后命令层 `commands::tests` running 17，17 过（`cmd-strict-post.log`）；`try_encode` 修前在严格包装下 libx264 判不可用、修后可用（`try-encode-pre.log`、`try-encode.log`）；`test_export_ab.py` 4/4；fmt、clippy correctness exit 0。
- **同一提交还包含 W6 残余收紧**（§3 W6 末段）：`ledger.py`、`bench_protocol.py`、`ledger_selftest.py`（60 → 65）。

### 修复循环 2（run 52986335074 → 提交 a5f9a22a）

- **失败**：只剩 `tests_c::cmd_c_export_exceptions_swap_cancel_samename_busy_diskfull_restart_retry`（Core PASS 151 / FAIL 2），`commands_tests_c.rs:608`：`plan_export_inner(...).unwrap()` 得到 `OUTPUT_CHANGED「素材已被替换或内容已更新：long.mp4」`。
- **根因**：测试第 4 步「编码中换片」在 Windows 上被系统拒绝（源文件被固定，测试按设计走「只导出原片」分支）；随后测试仍把原片副本改名覆盖回 `long.mp4` 并重扫。重扫正确识别出文件号变化，把旧行让位为 offline（按设计保留，原收藏与对局信息仍在旧行上）并登记新行，于是库里有两条同名 `long.mp4`。测试辅助 `pick` 取检索结果里第一条同名记录；Linux 上新行修改时间更新、排在前面，Windows 的 `CopyFile` 保留修改时间，两行排序并列，取到了旧的 offline 行，计划按旧身份核对而拒绝。产品行为（重扫另起新 ID、旧行保留、导出前按身份拒绝）都正确，问题在测试的选片方式依赖排序。
- **修法**：`pick` 只取唯一一条在线（非 offline）记录；在线记录多于一条直接判歧义失败（比原来更严，不再靠排序挑第一条）。其他断言未动。
- **本地复现与复测**：用一次性模拟补丁（`ci-fix/sim-win-pin.patch`，环境变量 `VM_SIM_WIN_PIN`：换片返回系统拒绝、副本保留修改时间，不入库）复现 Windows 条件：修前得到与 CI 完全相同的 `OUTPUT_CHANGED … long.mp4`（`sim-win-pin-pre.log`），修后通过（`sim-win-pin-post.log`）；不带模拟的命令层 17/17（`cmd-strict-post2.log`），fmt、clippy correctness exit 0。

### 最终 run 的 linux-tests 失败（未修，照实登记；详细分析见 §9）

`vm-library` 的 `reconnect::tests::v2_scan_replace_rolls_back_as_a_unit`（第六轮 V2 历史用例）在 linux-tests 失败：`reconnect.rs:711` 的 `assert!(scan_source(..).is_err())` 不成立，vm-library 69 过 1 败 2 忽略。a5f9a22a 相对 0bb5f671 只改了 `desktop/src-tauri/src/commands_tests_c.rs`（API 核实），同一用例在前三次 run 的 linux-tests 与本 run 的 Windows Core 中均通过。已到 2 次修复循环上限，按规则不再改代码、不重跑作业。

## 3. W1～W6 修复

修前证据来自 99cb3e9a 独立副本（`/workspace/work/pre99cb`，审核包 `stage-six.py` 插入随包反例，新目标目录）；修后来自开发副本与 CI。本轮新增的 `w1_*`～`w5_*`、`cmd_w*` 依赖新接口，在 99cb3e9a 上编译不过，修前证据只限审核包随带的 `review6_*` 反例（`evidence/round7/pre/`、`post/`，详见 `evidence/round7/batch1-notes.md`）。

| 项 | 修前（99cb3e9a + 随包反例） | 修后（沙箱） | 修后（CI Windows，受测提交） |
|---|---|---|---|
| `review6_` 库反例 | running 6：1 过 4 失败 1 忽略（第 5 项 `review6_rollback_locked_target_reports_truth` 是 `cfg(windows)`，Linux 不编译） | running 6：5 过 1 忽略（跨卷项需另一卷） | 全部 PASS，含 Windows 锁定项与跨卷项（`--ignored` 单跑，同 ID 合并为 PASS） |
| `review6_rc` 命令层反例 | running 4：1 过 3 失败 | 4/4 | 4/4 |
| `w6-bench.py`（审核包） | 退出 1（6 个变异全部被台账放行） | 退出 0（6 个全拒、合法对照通过） | —（台账作业用同一套 bench_protocol） |

### W1（P0）普通打开 / 待恢复列表进入时覆盖外部修改

- **根因**：恢复草稿时把「打开那一刻读到的磁盘新内容」追认为草稿基准；草稿没有持久化「基于哪一份磁盘工程」，三个入口（普通打开后恢复、待恢复列表重开、工程已在内存时恢复）各自判断。
- **修法**：草稿来源独立持久化（规范路径、来源内容摘要、卷号 + 文件号；沿用第六轮 `v1_second_save_with_noncanonical_new_path` 的身份比对）；所有入口统一走 `workspace::verify_draft_base`，不能证明同源时只允许查看、编辑、另存，原待恢复副本保留。文件：`crates/library/src/{drafts,workspace}.rs`、`src-tauri/src/commands.rs`、`ui/src/pages/Workbench.svelte`。
- **修前失败**：`review6_open_restore_changed_base`、`review6_pending_restore_changed_base` 失败（`evidence/round7/pre/review6-lib.log`）；审核包三项必验 1/3。
- **修后**：两项通过、`review6_archive_control` 对照仍过；三项必验 3/3。
- **测试**：`w1_matrix_open_entry`、`w1_matrix_pending_entry`、`w1_matrix_in_memory_and_direct_entries`、`w1_two_pendings_based_on_different_versions`、`w1_disk_changed_after_restore_close_reopen_and_retry`、命令层 `cmd_w1_open_pending_and_in_memory_restore_never_overwrite_changed_base`、e2e `W1.source_conflict_prompt_and_save_blocked`、`W1.keep_current_keeps_draft`。

### W2（P1）清理备份误删另一工程的唯一旧版

- **根因**：备份名按「工程 ID + 短横线」前缀匹配，ID 互为前缀的两个工程互相认领；同一毫秒两次保存会覆盖。
- **修法**：备份名 `v2~<工程ID十六进制>~<毫秒>~<序号>.vmproj`，按完整 ID 精确解析；旧格式、无法解析、损坏、他人备份一律保留；整次保存提交成功后才清理，每工程保留最近 5 份，被未完成保存记录引用的备份锁定。
- **修前失败 / 修后**：`review6_backup_pruning_isolated_by_project` 失败 → 通过。
- **测试**：`w2_backups_exact_owner_prefix_case_same_ms_and_restore_oldest_newest`、`w2_unknown_and_corrupt_backups_kept_failure_does_not_prune`。

### W3（P1）回滚失败仍报告「已恢复原状」

- **根因**：数据库登记失败后的文件还原没有读回核实；文件替换与数据库事务混在一个阶段。
- **修法**：`SaveJournal` 分阶段持久化（prepared → backed_up → replaced/created → 成功后删除；还原未核实 → rollback_failed，保留记录、回滚副本与备份，停止自动清理）；`rollback_write` 读回摘要一致才算成功，否则报「登记失败，文件未还原」并给备份位置；下次保存先重试还原；打开时提示未完成记录。
- **修前失败**：审核包 Windows 锁定用例 `review6_rollback_locked_target_reports_truth` 只能在 Windows 运行（修前无 Windows 运行记录，沙箱不编译）。
- **修后**：CI Windows Core 中该用例 PASS（见 §5）；沙箱跨设备用例 `w3_cross_device_store_db_rollback` 单跑 1/1。
- **测试**：`w3_crash_after_replace_keeps_backup_and_reports_on_restart`、`w3_new_file_undo_failure_and_db_busy_control`、`w3_rollback_failure_reports_truth_restart_and_retry`、`w3_target_replaced_again_is_not_overwritten`、命令层 `cmd_w3_save_not_restored_is_reported_and_retry_succeeds`、e2e `W3.not_restored_reported_and_retry`。

### W4（P1）数据库最后提交失败，内存工程已经改变

- **根因**：最外层 RELEASE 失败时没有撤销保存点，连接可能悬在事务里；命令层先改内存再提交。
- **修法**：`db::with_savepoint_checked` / `SavepointError`：RELEASE 或闭包失败都 ROLLBACK TO + RELEASE，最外层确保回到自动提交，无法确认时返回 `Unsettled` 由调用方隔离并重开连接；命令层先在会话副本上准备，提交成功后一次性交付。
- **修前失败 / 修后**：`review6_rc_release_failure` 失败 → 通过。
- **测试**：`db::w4_tests::w4_top_level_release_failure_rolls_back_and_retry`、`w4_nested_does_not_commit_or_rollback_caller_and_injected_commit_failure`、命令层 `cmd_w4_commit_failure_keeps_session_connection_and_retry`。

### W5（P1）确认仍能授权另一份素材

- **根因**：确认靠前端 `force` 与只采样 64–128 KiB 的快速指纹；确认后调换、采样区外改写、确认期间别处入库都能被旧确认放行。
- **修法**：规格不符（RECONNECT_MISMATCH）与库记录不符（RECONNECT_STALE）走同一个后端一次性凭据（绑定工程、revision、素材、路径、库行、候选完整身份 + 完整内容摘要、探测差异；用一次即失效、10 分钟过期、只在内存），`force` 不能跨过确认；完整摘要只在高风险确认时按需计算，可取消、有进度、全局单并发；提交期间固定候选（Windows 禁止改写）。
- **修前失败 / 修后**：`review6_non_sampled_edit_during_confirmation`、`review6_rc_indexed_during_prompt`、`review6_rc_mismatch_swapped` 失败 → 通过。
- **测试**：`w5_confirm_cannot_adopt_file_indexed_by_another_action`、`w5_full_digest_one_pass_cancel_progress_and_gate`、命令层 `cmd_w5_mismatch_and_stale_share_one_token_flow`、`cmd_w5_two_decodable_videos_probe_reconnect_undo_save_export`、`cmd_w5_confirm_token_expires_after_10_minutes`、e2e `W5.mismatch_confirm_uses_token`。
- **CI 暴露的问题（中间提交 1de6395f，run 52897180659）**：`cmd_w5_two_decodable_videos…` 在 Windows 失败——随包 ffmpeg n7.1.1 只开 `file,pipe` 协议，7.1 起 `-i -` 映射到 `fd:` → Protocol not found → BrokenPipe。修为显式 `pipe:0`/`pipe:1`（测试与 vmtest 取证辅助，产品路径本来就不用 `-`），在 2efcb27d 之后的 CI 中通过。

### W6（P1）压力分析与台账放行互相矛盾的数据

- **根因**：合法场景与被测数据混在一起（首帧期望取样本自报值、切换只核对每条记录内部自洽、无独立轮转表）；台账只核对总数；摘要、分析器附件、原始重算、最终 CSV 之间没有逐项一致性检查。
- **修法**：`docs/rewrite/tools/bench-scenario.json`（协议 `vm-bench-protocol/2`：素材、每轮顺序、首帧第 0 帧、100 项切换轮转表、每轮 5 次取消、恢复阈值、采样窗口、查询词表与 50 条序列、索引规模、容差）与共用向量 `bench-vectors.json`；`bench.rs`、`bench_protocol.py`、`ledger.py` 两端只从这里读场景；台账做附件 / 原始重算 / 摘要 / 最终 CSV 四处一致核对（写完 benchmarks.csv 后读回核对，不一致退出 3）。
- **修前失败 / 修后**：审核包 `w6-bench.py` 修前退出 1（6 个变异全部放行）→ 修后退出 0（6 个全拒，合法对照通过）；逐项原因见 `evidence/round7/w6-notes.md`。
- **测试**：`w6_shared_vectors_reject_with_expected_reason`、`w6_scenario_matches_constants`、`w6_app_bench_declares_protocol_and_switch_frame`；台账自检新增 13 个 `w6_ledger_*`；`bench_crosscheck` 41 → 50。
- **W6 残余（本轮收尾已处理）**：原实现只在附件声明协议 2 时才核对切换帧号，删掉 `protocol` 字段即可绕过。本轮 CI 产物已确认真实数据都带 `vm-bench-protocol/2` 与逐次切换帧号，于是在 `bench_protocol.py` 增加 `PRE_PROTOCOL2_COMMITS`（第一～六轮受测提交、第六轮中间提交 ce20e286、文档提交 d9ec311b）与 `protocol_required(commit)`：`ledger.py` 按 summary.json 的受测提交决定，名单外的提交（含不认识的提交）必须声明协议 2，缺字段或声明别的版本 → 证据无效、退出 3，且强制核对切换帧号；名单内的历史提交按原规则容忍，历史运行仍能逐字节重算。自检新增 5 项 `w7_*`（3 个反例 + 历史提交对照 + 新提交合法对照），**修前副本 62/65**（3 个反例全部放行，其中「删字段 + 切换帧号改成 8」被判达标），**修后 65/65**（`evidence/round7/ci-fix/ledger-selftest-*`）。Rust 端 `vmtest analyze-bench` 仍按附件是否声明协议决定（台账才是放行关口），列入遗留。

## 4. A～D 应用闭环

详细说明见 `evidence/round7/batch3/batch3-notes.md`；下列数字为沙箱 2026-12-31 复核（`batch3/final/`）与 CI 结果。前端数字是 headless Chromium（2 核沙箱）回放，只作诊断与回归，不代替 Windows 真机 WebView2 的 PERF 验收。

| 计划 | 可执行测试 | 数字 | BLOCKED 与解阻条件 |
|---|---|---|---|
| A 查找 | `search::tests::a_search_json_echoes_request_id_and_three_timings`、`searchtrace::tests::a_trace_per_request_ids_segments_and_percentiles`、vitest `searchflow.test.ts` 10 项、e2e `A.stale_search_keeps_selection_and_player`、`A.request_timeline_merged_by_id` | 合成库 1k / 10k 各 50/50 完整：输入→首屏 P50 25.9 / 27.3 ms，P95 31.5 / 39.7 ms；后端三段合计 P50 0.491 / 4.665 ms，P95 0.684 / 5.712 ms。只做时长相减，不相减不同进程的时钟；陈旧回包不改选中、首屏、播放对象 | 185 条冻结快照（需用户在隔离机导出去标识只读快照，按 `vmtest searchtrace` 同协议回放）；MATCH-02/03（需真机新录像与获准的独立测试资料目录，`verify.ps1 -Suite LiveMatch -TestProfile <目录>`） |
| B 工作台 | `commands::tests_b::cmd_b_workbench_flow_matrix`（同一组工程 13 步：打开→崩溃重启→直接恢复→保存→外部改盘→来源冲突→稍后处理→待恢复列表重开→只读→另存→异 ID→归档失败只读→重试归档）、`tests_b::cmd_b_kills_template_insufficient_supplement_lock_batch_undo_reopen`、e2e `B.workbench_matrix_buttons`、新脚本 `ui/e2e/null-id-recover.cjs`（拒绝→提示重试→补齐后恢复，4/4）；r3 空 ID 脚本保留为历史对照（2/3，按设计） | 命令层记录与前端夹具 `b-matrix.json` 双向比对；e2e 53/53 | UI-01～06、PLAY-01～04 需专用机与真实窗口录屏 |
| C 导出 | `tests_c::cmd_c_export_chain_frames_history_restart_reopen`、`tests_c::cmd_c_aspect_matrix_original_contain_stretch_quicksar`、`tests_c::cmd_c_export_exceptions_swap_cancel_samename_busy_diskfull_restart_retry`、`thumbs::tests::quick_sar_dar_reading_ignores_trailing_fields`；工具 `scripts/export_ab.py`（自测 4/4） | 手动 30 s 1,800 帧（第 600、1,140 帧换段，解码核对）、模板 18 s 1,080 帧、变体 29 s 1,740 帧、两组 10 s 各 600 帧；5 个任务登记 5 份成片，重启后历史 5 条、摘要不变；画幅矩阵 5 源 × 4 方式 20 行（旋转源快速 SAR 按「旋转」原因拒绝）；异常 10 种 | GPU NVENC/QSV/AMF（需对应硬件，`export_ab.py --encoders nvenc,qsv,amf --pairs 5`；只能试编码不算完成）；新旧版同机交替 ≥5 对与 105% 门槛（需同一台 Windows 上新旧两个发布构建） |
| D 资源 | `memtrim::tests::d_every_call_and_async_result_recorded`、`d_failures_recorded_and_show_retried_on_next_event`、`d_suspend_rejected_and_sync_failure_recorded`、`d_rollback_switch_and_rapid_toggle`、`d_log_file_and_ring_cap`，Windows 另加 `d_win_trysuspend_handler_reports_hresult_and_result`；vitest `resumecheck.test.ts` 4 项；e2e `D.resume_state_preserved`、`D.resume_rapid_toggle_workbench_dirty`；`test_exit_residue_check.py` 3/3 | memtrim 改为状态机逐步记录（派发、SetIsVisible、取 CoreWebView2、TrySuspend 回调 HRESULT 与结果），恢复失败下次窗口事件重试；`VM_HIDDEN_SUSPEND=0` 回退开关保留；Clippy 全工作区 82 → 21（correctness 0） | 最小化 1/5/15/30/60 秒与长时、各场景的真机还原计时（`minrestore-check.ps1`）；前台常驻内存每次一项交替 ≥5 对（`foreground-ab.ps1`）；VM-34 安装/升级/降级/卸载 |

## 5. CI 计数：两轮对比

| 套件 | 第六轮 run 52768434755（99cb3e9a） | 第七轮 run 52991536782（a5f9a22a） |
|---|---|---|
| Windows Core | 104/104 | **153/153**（Rust 逐条 + 命令层 17 项 + memtrim + 跨卷项；fmt、clippy correctness 通过） |
| Windows Media | 57/57 | 57/57 |
| Windows Package | 16/16 | 16/16 |
| Windows UI | 58 PASS + 7 NOT_RUN（人工） | **68 PASS** + 7 NOT_RUN（人工） |
| Windows Bench | 11 PASS + 2 NOT_RUN（人工） | 11 PASS + 2 NOT_RUN（人工） |
| GateSelfTest | 40/40 | **50/50**（含新增 `GATE.case_merge_selftest`） |
| linux-tests cargo | 全部通过 | vm-core 27/27、vm-jobs 1/1、**vm-library 69 过 1 败 2 忽略**；cargo 在 vm-library 失败后停止，vm-media、vmtest 单测**在该作业未运行**（Windows Core 照常全量运行） |
| linux-tests Media（系统 ffmpeg，只作交叉参考） | 47/47 | 47/47（该步骤 `!cancelled()` 照常执行） |
| compare / ledger | 成功 | 成功 |

不同层次的数字不能相加。各套件 summary.json 在 `evidence/round7/ci-52991536782/windows/`。

## 6. 台账与性能表

- **生成方式**：CI ledger 作业有产物（`ledger`，ID 18344048277）。本地用 `ledger_suite.sh` 把同一 run 的其余五个产物作为输入，运行 `docs/rewrite/ledger.py <产物> <out> a5f9a22a5b7233887df7872749efd11394213188 52991536782 1 --generator a5f9a22a…`，退出 0；`acceptance.csv`、`benchmarks.csv` 与 CI ledger 产物**逐字节一致**（`evidence/round7/ci-52991536782/local-ledger/cmp.txt`）。仓库里的两张表直接用这份 ledger.py 输出覆盖，没有手改。
- **72 项**：PASS 13 / NOT_RUN 46 / BLOCKED 5 / DEFERRED 8 / FAIL 0，与第六轮**完全相同**；逐项比较「状态」与「通过/必过」两列，没有一项变化。变化的只是「提交号」「CI 运行」「证据（summary.json 所在运行）」三列（201 格）。PASS：VM-03、VM-04、VM-09、VM-10、VM-15、VM-27、DATA-01、DATA-02、DATA-03、DATA-06、MED-03、MED-05、MATCH-01。BLOCKED：VM-01、VM-13、VM-32、VM-34、DATA-04。
- **DATA-03、DATA-06 的说明**：按审核方意见，不写成「重开后仍通过」。两项的必过子项里有 `v2_scan_replace_rolls_back_as_a_unit`，台账读的是 Windows Core 结果（通过）；同一用例在 linux-tests 失败（§9）。VM-19（23/23）、VM-23（28/28）的自动子项全部通过，但整项仍是 NOT_RUN（需要人工或真机证据）。
- **50 行性能表**：18 行有结果，32 行 NOT_RUN，判定分布与第六轮相同：达标 5、已记录 5、达标（空库）2、样本足够（无旧版对照，不能判 105%）2、样本足够（无旧版同机对照，不能判 105%）2、诊断达标 1、检索层达标 1、NOT_RUN 32。变化的只是数值与「构建标识」「原始记录位置」三列（43 格）。已验证证据文件 449 个（第六轮 370），清单 5 份，证据/清单/CSV 一致性问题 0。
- **为什么没有变化**：第七轮新测试没有映射到 `ledger-map.json`（见结论第 4 条），而剩下的 NOT_RUN/BLOCKED 项缺的是真机、人工或真实素材，CI 无法补齐。

## 7. 历史回归（本地，对 run 52991536782 产物与 a5f9a22a 源码）

| 回归 | 第六轮基线 | 本轮 |
|---|---|---|
| ledger_selftest | 47/47 | **65/65**（新增 13 个 `w6_ledger_*` + 5 个 `w7_*`） |
| bench_crosscheck | 41/41 | **50/50**（含 W6 双端向量 9 组，两端一致 50，不一致 0） |
| retest-bench | 44/44 | **53 行**（内置注入 49，检出 52，对照 0 问题；原 44 行逐字相同） |
| audit-perf5 / audit-perf6 | 4/4、13/13 | 4/4、13/13（退出 0） |
| audit-gate / audit-ledger3（+check 4/4）/ audit-paths4 | 通过 | 通过（5/5、4/4、5 种注入全拒） |
| w6-bench.py（审核包） | 修前退出 1 | 退出 0（6 个变异全拒，合法对照通过） |
| verify-ci.py / check-real.py（第七轮改编版，`/workspace/work/r7final/repro7/adapt.py` 按本 run 独立核定预期值） | — | 退出 0：72/50 行归一化差异 0，播放首帧 50 次 P50 33.6 / P95 41.4 ms，切换 300、取消 15，三轮压力恢复 65.1 / 63.4 / 60.8 MiB |
| 第六轮表重算 | — | 用 a5f9a22a 的 ledger.py 重算 run 52768434755，两表与 `evidence/round6/ci-52768434755/` 逐字节一致（历史提交按 `PRE_PROTOCOL2_COMMITS` 原规则容忍） |
| e2e / independent-r4 / audit-offline | e2e 44/44 | e2e 53/53、null-id 4/4（沙箱 2026-12-31 批次 3 复核，`evidence/round7/batch3/final/`）；r4 4/4、r3 2/3（按设计）、offline 退出 0（批次 1 复核，`batch1-notes.md`） |

日志：`evidence/round7/ci-52991536782/local-ledger/`。

## 8. W6 残余处理

第六轮残余：只在附件声明 `vm-bench-protocol/2` 时才核对切换帧号，删字段即可绕过。处理（提交 0bb5f671，随 a5f9a22a 受测）：`bench_protocol.py` 增加 `PRE_PROTOCOL2_COMMITS`（第一～六轮受测提交、ce20e286、d9ec311b）与 `protocol_required(commit)`，`ledger.py` 按 summary.json 的受测提交决定——名单外的提交必须声明协议 2，缺字段或其他版本 → 证据无效、退出 3，并强制核对切换帧号。证据：自检修前副本 62/65（3 个反例全放行，其中「删字段 + 切换帧号改成 8」被判达标），修后 65/65；本 run（a5f9a22a 不在名单内）的真实附件都声明协议 2，台账在强制规则下退出 0、两表与 CI 逐字节一致；第六轮历史运行仍逐字节重算。未处理：Rust 端 `vmtest analyze-bench` 仍按附件是否声明协议决定（台账才是放行关口），列入遗留。

## 9. linux-tests 失败分析（v2_scan_replace_rolls_back_as_a_unit）

**CI 原文**（`evidence/round7/ci-52991536782/linux/cargo-test-excerpt.log`）：

```
test reconnect::tests::v2_scan_replace_rolls_back_as_a_unit ... FAILED
thread 'reconnect::tests::v2_scan_replace_rolls_back_as_a_unit' panicked at crates/library/src/reconnect.rs:711:9:
assertion failed: crate::scan::scan_source(&c, &src,
        &std::sync::atomic::AtomicBool::new(false)).is_err()
test result: FAILED. 69 passed; 1 failed; 2 ignored; 0 measured; 0 filtered out; finished in 6.49s
```

**用例做了什么**：写入 `lib/a.mp4`（300,000 字节）→ 扫描登记 → `remove_file` → 立刻写入同名、同大小、内容不同的文件 → 建临时触发器（更新 `superseded_by` 就 ABORT）→ 期望第二次扫描走「同路径换文件」分支，触发器让扫描整体失败，库表不变。

**扫描判定**（`crates/library/src/scan.rs` 第 168～174 行）：

```
replaced = identity_differs
        || (changed && status != "recording" && osize >= 131_072 && 内容签名不同)
```

`status` 是库里上一次扫描记下的状态。首次扫描时文件刚写入不足 8 秒（`STABLE_MS`），所以状态是 `recording`，第二个条件一定不成立；能否判为换片完全取决于 `file_identity`（Unix 上是 dev + inode）是否变化。

**根因（沙箱 ext4 上已复现；CI runner 上没有单独实证）**：ext4 把刚释放的 inode 立刻分配给同目录新建的文件，身份不变 → 走「同一文件内容变化」分支（保留 ID、媒体版本 +1），不更新 `superseded_by`，触发器不触发，扫描成功，断言失败。证据（`evidence/round7/ci-52991536782/ext4-repro/`）：1 GiB ext4 回环盘上，Python 删后同名新建 200/200 复用 inode；原用例单项 10 次 0 过 10 败，失败行与 CI 相同；vm-library 全量 **69 过 1 败 2 忽略，与 CI 数字完全一致**；同一二进制在 overlay /tmp 上全量 70/70（忽略 2）。前三次 run 通过的原因推测是并行用例同时建删文件，打乱了 inode 分配，属于偶发（推测）。Windows 上通过的原因推测是 NTFS 文件号含序列号，重建后会变（推测）。

**确定性修法建议（第八轮，CI 上未实证）**：

1. **测试修法（建议先做）**：旧文件先改名到库外并保持存活，再写新文件，保证新 inode，并加断言确认前提成立（`ext4-repro/v2-test-fix-proposal.diff`，只改测试，不改断言含义）。沙箱验证：ext4 单项 10/10、全量 70/70；overlay 全量 70/70。补丁**没有提交**。
2. **产品判定（需单独评审）**：同一问题也会出现在真实使用中——在 ext4 等会立刻复用 inode 的文件系统上，用户删掉一个刚录完（不足 8 秒）的文件、再放入同名同大小的另一段，扫描会把新内容当成「续录」，沿用旧 ID 和人工标记。可以考虑：在录像中状态下，若 `osize ≥ 128 KiB` 且新大小 ≥ 旧大小、但 64～128 KiB 区间签名不同，就判为换片（续录只在末尾追加，这一段不应该变；`r6_overwrite_in_place_vs_continued_recording` 需要一并复核），或者补充「创建时间/ctime 变化」作为身份的一部分。产品行为改动需要审核方确认，不在本轮范围内。

## 10. 兼容与回退

- 草稿/归档新字段一律 `serde(default)`：旧草稿没有来源记录 → 视为来源不可靠（只能查看、编辑、另存），不会默认写回原工程。
- 备份新名 `v2~<ID十六进制>~<毫秒>~<序号>.vmproj`：旧格式备份不被新清理认领；回退到旧版时新格式备份原样保留，只是不再自动清理。
- `save-journal/` 记录与回滚副本只在保存失败或崩溃时留下；旧版不读它们，也不删。
- RECONNECT_MISMATCH 的 `details` 改为对象（含 `confirm_token`）；旧前端只发 `force` 时会一直收到确认请求（安全方向）。
- 查找 `request_id` 是可选字段，新旧前后端任意组合都按序号退回旧判定；导出 jobstore 表结构不变。
- 最小化挂起可用 `VM_HIDDEN_SUSPEND=0` 关闭；`VM_MEMTRIM_LOG` 不设时不写文件。
- 台账：历史提交按 `PRE_PROTOCOL2_COMMITS` 原规则重算（第六轮逐字节一致）；新提交强制协议 2。
- 测试与工具只进仓库，不进安装包和启动路径，没有新增运行时依赖；安装包 8,099,224 字节（第六轮 8,059,614，+39,610）。
- 回退：代码可按提交回退到 `d9ec311b`（第六轮文档提交，代码同 99cb3e9a）；只回退批次 3 时回到 `1de6395f`，`b-matrix.json` 与 `commands_tests_b.rs` 必须一起回退。

## 11. 体积、内存、CPU、速度（compare 作业，同一 CI 虚拟机，空库）

| 项 | v0.26（本 run 同机） | 第六轮 | 第七轮 |
|---|---:|---:|---:|
| 安装包 | 34,540,275 字节 | 8,059,614 字节 | 8,099,224 字节（7.72 MiB） |
| 基础安装目录 | 119,855,244 字节 | 25,714,522 字节 | 25,815,898 字节 |
| 窗口出现（3 次，ms） | 4905/958/634 | 108/63/79 | 848/66/67（首次冷启动偏慢，虚拟机波动） |
| 前台空闲私有工作集 | 51.2 MiB | 65.7 MiB | 68.3 MiB |
| 最小化 / 还原后 | 27.8 / 18.1 MiB | 20.6 / 37.0 MiB | 20.3 / 35.7 MiB |
| 前台空闲 CPU | 0.059% | 0.254% | 0.091% |

最小化挂起交替 5 对（中位数，关→开）：最小化 66.7 → 34.9 MiB，还原后 50.5 → 32.5 MiB，前台 69.5 → 70.7 MiB（无改善）。前台空闲仍比旧版高约 17 MiB。导出中位数（各 5 次，libx264）：单片拉伸 a 2.129 s、单片拉伸 b 4.412 s、手动 6.914 s、击杀速剪 4.366 s；没有新旧版同机对照，不能判 105%。检索查询层 1k P50 0.69 / P95 0.85 ms，10k P50 6.56 / P95 7.95 ms。

## 12. 遗留与第八轮建议

1. **linux-tests 修复**（§9）：先合入测试修法并在 CI 上确认 vm-library 全量通过、vm-media/vmtest 在 linux-tests 中恢复运行；再评审产品判定是否在录像中状态也看内容签名。
2. **ledger-map.json 映射**：把第七轮 W1～W6、A～D 测试（Core 49 项、E2E 9 项）按审核包 04 表的派工加入对应验收项的必过子项，用 `ledger_map_gen.py` 生成，并复核每项实际运行数量（0 项不算通过）。
3. **真机与人工**：MATCH-02/03、UI-01～06、PLAY-01～04、GPU NVENC/QSV/AMF（`export_ab.py`）、185 条冻结库、VM-34 安装/升级/降级/卸载、新旧版同机 105% 对照、最小化 1/5/15/30/60 秒还原计时与前台内存交替对照（`minrestore-check.ps1`、`foreground-ab.ps1`），按 `manual-checks.md` 回传原始记录。
4. Rust 端 `vmtest analyze-bench` 与台账一样，按受测提交强制协议 2。
5. 原有风险仍在：内容签名只采样 64～128 KiB；保存核对与替换之间的极小竞态窗口；FAT/exFAT 不支持硬链接时报错；命令层用固定探测结果；ACL 拒绝与断电只做模拟；Clippy 剩 21 条非正确性警告（第六轮 82）；前台内存高于旧版。
6. 流程：本轮 4 次代码 CI 中 3 次是 Windows 随包 ffmpeg 能力差异（无 lavfi、无 fd:）和平台文件语义差异导致的测试问题。建议第八轮把严格 ffmpeg 包装（`evidence/round7/ci-fix/ffstrict-ffmpeg.py`）和 ext4 临时目录放进 linux-tests，提前暴露这类问题。

## 13. 复跑命令与证据

```
# 台账（ubuntu 或沙箱，产物用 GitHub API 下载 run 52991536782 的全部 artifacts）
python3 docs/rewrite/ledger.py <产物目录> <out> a5f9a22a5b7233887df7872749efd11394213188 52991536782 1 --generator a5f9a22a5b7233887df7872749efd11394213188
python3 docs/rewrite/tools/ledger_selftest.py out.json
python3 docs/rewrite/tools/bench_crosscheck.py <vmtest> desktop/tools/vmtest/src/bench.rs out.json
python3 docs/rewrite/review-round5/repro/retest-bench.py <vmtest> desktop/tools/vmtest/src/bench.rs out.json
python3 docs/rewrite/review-round6/repro/w6-bench.py <vmtest> out.json docs/rewrite <产物目录>
# Rust（desktop/ 下）
cargo test --locked -p vm-core -p vm-library -p vm-media -p vm-jobs -p vmtest
cargo test --locked -p valmoments-studio --bin valmoments-studio -- commands::tests --test-threads=1   # 仅 Windows
# linux-tests 失败复现（需 sudo）
bash docs/rewrite/evidence/round7/ci-52991536782/ext4-repro/repro.sh <vm-library 测试二进制>
```

证据：`docs/rewrite/evidence/round7/`（pre/post、batch1-notes、w6-notes、batch3、ci-fix、ci-52897180659-notes、`ci-52991536782/`：jobs/artifacts 清单、CI ledger 产物、Windows 各套件 summary.json 与命令层日志、compare 摘录、linux-tests 失败摘录、本地台账重算日志、ext4 复现），清单 `evidence/round7/evidence-manifest.json`（evidence_manifest.py 生成，无 >1 MB 文件）。
