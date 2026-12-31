# 第七轮批次 1（W1–W5）说明

日期：2026-12-31（Asia/Shanghai）。开发副本 = d9ec311b 源码包 + 本批改动（未推送，无 .git）。
修前独立副本 = 99cb3e9a（`/workspace/work/pre99cb`，用审核包 `stage-six.py` 插入随包反例，新目标目录 `pre-target`）。
本说明的数字均按本目录日志核对（不照抄回报）：修后 `post/`，修前 `pre/`。批次 1 的前端结果留在沙箱（`/workspace/work/round7/logs/e2e-2.log`，PASS 48 / FAIL 0）；批次 2 复跑的前端日志在 `post/batch2/ui/`（同为 48/48）。

## 总表

| 项目 | 修前（99cb3e9a + 随包反例） | 修后 |
|---|---|---|
| `review6_` 库反例（`pre/review6-lib.log` / `post/review6-lib.log`） | running 6：1 过 4 失败 1 忽略 | running 6：5 过 0 失败 1 忽略 |
| `review6_rc` 命令层反例（`pre/review6-cmd.log` / `post/review6-cmd.log`） | running 4：1 过 3 失败 | running 4：4 过 |
| Rust 全量 `cargo test -p vm-core -p vm-library -p vm-media -p vm-jobs -p vmtest`（`post/rust-test.log`） | — | running 27+1+71+1+4+2+5 = **111**：109 过、2 忽略（跨卷两项，见下） |
| 命令层 `commands::tests`（`post/cmd-test.log`，Linux） | — | running 11：11 过 |
| e2e（`ui_e2e.sh`，`work/round7/e2e-2`） | 第六轮 44 | **48/48**（新增 4 项，见 W1/W3/W5） |
| fmt / clippy correctness（core 与 workspace） | — | 全部 exit=0 |

审核包说修前库反例「1 过 5 失败」：第 5 项 `review6_rollback_locked_target_reports_truth` 是 `#[cfg(windows)]`，Linux 不编译，所以沙箱是 1 过 4 失败（不是漏跑）。
修前失败证据只限 `review6_` 反例：本批新增的 `w1_*`～`w5_*`、`cmd_w*` 依赖新接口（草稿来源、`SavepointError`、确认凭据等），在 99cb3e9a 上编译不过，无法给出修前运行结果。

两项默认忽略：`review6_cross_volume_db_rollback`（需 `VM_REVIEW_VOLUME` 指向另一卷）与 `w3_cross_device_store_db_rollback`（需 `VM_TEST_OTHER_DEVICE`）。后者在沙箱用另一文件系统目录单独跑过：`post/cross-device.log` running 1，1 过。

## W1 · P0　普通打开 / 待恢复列表进入时覆盖外部修改

- 根因：恢复草稿时把「打开那一刻读到的磁盘新内容」追认为草稿的基准，草稿本身没有持久化「基于哪一份磁盘工程」，三个入口（普通打开后恢复、待恢复列表重开、工程已在内存时恢复）各自判断，结果把旧草稿保存回被外部修改过的原位置。
- 改动：草稿来源独立持久化（规范路径、来源内容摘要、文件身份 = 卷号 + 文件号；沿用第六轮 `v1_second_save_with_noncanonical_new_path` 的身份比对，不退回字符串比路径）。所有入口统一走 `workspace::verify_draft_base`；不能证明同源时只允许查看、编辑、另存，原待恢复副本保留。
- 文件：`desktop/crates/library/src/drafts.rs`（`DraftBase`、`write_session_base`/`session_base_for`、`archive_project_with`、`restore_pending_ext`）、`desktop/crates/library/src/workspace.rs`（`verify_draft_base`、`restore_verdict`、`annotate_recovery`、`same_target`）、`desktop/src-tauri/src/commands.rs`（`open_project_inner`、`resolve_recovery_inner`、`reopen_pending_inner`）、`desktop/ui/src/pages/Workbench.svelte`、`desktop/ui/src/lib/{api,types}.ts`。
- 测试：`review6_open_restore_changed_base`、`review6_pending_restore_changed_base`（修前失败 → 修后通过）、`review6_archive_control`（两边都过）；新增 `w1_matrix_open_entry`、`w1_matrix_pending_entry`、`w1_matrix_in_memory_and_direct_entries`、`w1_two_pendings_based_on_different_versions`、`w1_disk_changed_after_restore_close_reopen_and_retry`、命令层 `cmd_w1_open_pending_and_in_memory_restore_never_overwrite_changed_base`、e2e `W1.source_conflict_prompt_and_save_blocked`、`W1.keep_current_keeps_draft`。
- 审核包三项必验（原字节不变、草稿可找回、正常另存可用）：修前 1/3，修后 3/3。

## W2 · P1　清理备份误删另一工程的唯一旧版

- 根因：备份名按「工程 ID + 短横线」前缀匹配，ID 互为前缀的两个工程互相认领；同一毫秒两次保存会覆盖。
- 改动：备份名 `v2~<工程ID十六进制>~<毫秒>~<序号>.vmproj`（`backup_name`/`parse_backup_name`），按完整 ID 精确解析；旧格式、无法解析、内容损坏、属于别的工程的备份一律保留；只在整次保存提交成功后清理，每个工程留最近 5 份，本次备份与其他未完成保存记录仍要用的备份锁定不删。
- 文件：`desktop/crates/library/src/workspace.rs`（`make_backup`、`prune_backups`、`journal_backups`）。
- 测试：`review6_backup_pruning_isolated_by_project`（修前失败 → 修后通过）；新增 `w2_backups_exact_owner_prefix_case_same_ms_and_restore_oldest_newest`、`w2_unknown_and_corrupt_backups_kept_failure_does_not_prune`。

## W3 · P1　回滚失败仍报告「已恢复原状」

- 根因：数据库登记失败后的文件还原没有核实，还原失败（被占用、被再次替换）也报「已恢复」；文件替换与数据库事务混在一个阶段里。
- 改动：`SaveJournal` 分阶段持久化（prepared → backed_up → replaced/created → 成功后删除；还原未核实 → rollback_failed，保留记录、回滚副本与备份，停止自动清理）；目标同卷做回滚副本（优先硬链接）；`rollback_write` 只有读回摘要一致才返回成功，否则报「登记失败，文件未还原」并给备份位置；下次保存先重试还原；打开时提示未完成记录。
- 文件：`desktop/crates/library/src/workspace.rs`（`SaveJournal`、`write_journal`/`read_journal`/`note_journal`、`rollback_write`、`make_rollback`）、`desktop/src-tauri/src/commands.rs`、`Workbench.svelte`。
- 测试：新增 `w3_crash_after_replace_keeps_backup_and_reports_on_restart`、`w3_new_file_undo_failure_and_db_busy_control`、`w3_rollback_failure_reports_truth_restart_and_retry`、`w3_target_replaced_again_is_not_overwritten`（另有默认忽略的 `w3_cross_device_store_db_rollback`，沙箱单独跑通），命令层 `cmd_w3_save_not_restored_is_reported_and_retry_succeeds`，e2e `W3.not_restored_reported_and_retry`。审核包 Windows 锁定用例 `review6_rollback_locked_target_reports_truth` 已并入 Core 期望列表（`verify.ps1` Expect），只能在 CI Windows 运行。

## W4 · P1　数据库最后提交失败，内存工程已经改变

- 根因：最外层 RELEASE（即提交）失败时没有撤销保存点，连接可能悬在事务里；命令层先改内存工程再提交，提交失败后内存与数据库不一致。
- 改动：`db::with_savepoint_checked` / `SavepointError`：RELEASE 或闭包失败都 ROLLBACK TO + RELEASE，最外层确保回到自动提交；无法确认时返回 `Unsettled`，调用方隔离并重开连接；嵌套时只撤销自己的保存点。命令层先在会话副本上准备，数据库提交成功后一次性交付。
- 文件：`desktop/crates/library/src/db.rs`、`desktop/crates/library/src/reconnect.rs`（`TargetError::DbUnsettled`）、`desktop/src-tauri/src/commands.rs`、`state.rs`。
- 测试：`review6_rc_release_failure`（修前失败 → 修后通过）；新增 `db::w4_tests::w4_top_level_release_failure_rolls_back_and_retry`、`w4_nested_does_not_commit_or_rollback_caller_and_injected_commit_failure`、命令层 `cmd_w4_commit_failure_keeps_session_connection_and_retry`。

## W5 · P1　确认仍能授权另一份素材

- 根因：确认靠前端 `force` 与快速指纹（只采样 64–128 KiB）；确认后调换文件、采样区以外改写、确认期间别处入库都能被旧确认放行。
- 改动：规格不符（RECONNECT_MISMATCH）与库记录不符（RECONNECT_STALE）走同一个后端一次性凭据（绑定工程、revision、素材、路径、库行、候选完整身份 + 完整内容摘要、探测差异，用一次即失效、10 分钟过期、只在内存），`force` 不能跨过确认；完整摘要只在高风险确认时按需计算，可取消、有进度、全局单并发，启动与扫描不做全库哈希；提交期间固定候选（Windows 禁止改写）。
- 文件：`desktop/crates/library/src/identity.rs`（`full_digest`、`DigestCtl`、`pin_path`）、`reconnect.rs`（`Confirm`、`needs_confirm`、`current_confirm`、`resolve_target_ctl`）、`desktop/src-tauri/src/commands.rs`（`PendingConfirm`、`issue_token`、`digest_candidate`、`reconnect_check_progress`、`cancel_reconnect_check`）、`main.rs`、前端。
- 测试：`review6_non_sampled_edit_during_confirmation`、`review6_rc_indexed_during_prompt`、`review6_rc_mismatch_swapped`（修前失败 → 修后通过）；新增 `w5_confirm_cannot_adopt_file_indexed_by_another_action`、`w5_full_digest_one_pass_cancel_progress_and_gate`、命令层 `cmd_w5_mismatch_and_stale_share_one_token_flow`、`cmd_w5_two_decodable_videos_probe_reconnect_undo_save_export`（PATH 上的 ffmpeg 生成两段可解码视频，成片第 0/30 帧亮度核对），e2e `W5.mismatch_confirm_uses_token`。
- 批次 2 补测（本轮遗留第 3 项）：`commands::tests::cmd_w5_confirm_token_expires_after_10_minutes`——10 分 1 秒后凭据作废、重新询问、无副作用、过期凭据重放无效；边界对照 9 分 59 秒内新凭据有效、确认一次成功。测试只在 `cfg(test)` 下把单调时钟往后拨（`CLOCK_SKEW`），产品路径与原断言不变。已加入 `verify.ps1` 的命令层期望列表。

## 兼容与回退

- 新字段一律 `serde(default)`：旧草稿、旧归档没有来源记录 → 视为来源不可靠（只能查看、编辑、另存），不会被默认写回原工程。
- 旧格式备份（`<ID>-<毫秒>.vmproj`）不被新清理认领，也不被旧版前缀清理误匹配新格式（新名以 `v2~` 开头）；回退到旧版时新格式备份原样保留，只是不再自动清理。
- RECONNECT_MISMATCH 的 `details` 改为对象（含 `confirm_token`、差异列表）；前端已同步。旧前端只发 `force` 时会一直收到确认请求（安全方向）。
- `save-journal/` 记录与回滚副本只在保存失败或崩溃时留下；回退旧版不会读它们，但也不会删，备份位置写在提示里。

## 沙箱无法执行的项与解阻

| 项目 | 原因 | 解阻 |
|---|---|---|
| `review6_rollback_locked_target_reports_truth`（W3 文件锁）、`identity::pin_path` 的 Windows 共享模式 | `cfg(windows)`，依赖 Windows 文件句柄语义 | CI studio-windows 的 Core 套件（已加 Expect，核对 running 数） |
| 命令层在 Windows 上的运行（硬链接、短名/长名） | 沙箱是 Linux（命令层在 Linux 能跑：11/11，现 12 项） | CI Core 套件 `core.cmd_test` |
| `review6_cross_volume_db_rollback` | 需要另一盘的可写临时目录 | CI 在 RUNNER_TEMP 与系统临时目录不同盘时运行，否则如实记 BLOCKED |
| 桌面 crate Windows 交叉检查 | 批次 1 时 embed-resource 不认假 windres（`post/win-check-studio.log` exit=101） | 批次 2 改用 llvm-rc 外观的 zig rc 包装，结果见 `w6-notes.md` 与 `post/batch2/win-check-studio.log` |

## 批次 2 收尾（本轮遗留 6 项）

| 项 | 结果 | 证据 |
|---|---|---|
| 1. 本说明 | 已按日志核对后写成 | 本文件 |
| 2. 删除 `desktop/src-tauri/gen/schemas/` | 已删（Tauri 构建脚本每次编译桌面 crate 都会重新生成；`desktop/.gitignore` 已忽略 `src-tauri/gen/`，推送脚本不读 .gitignore，所以每次核对后都要删，`batch2-final.sh` 末尾执行） | `sandbox-scripts/batch2-final.sh` |
| 3. 凭据 10 分钟过期测试 | `cmd_w5_confirm_token_expires_after_10_minutes` 通过；命令层 running 12，12 过；已加入 `verify.ps1` 命令层期望列表 | `post/batch2/cmd-ttl.log`、`post/batch2/final-cmd-test.log` |
| 4. pwsh 语法解析 | pwsh 7.7.1 linux-arm64 装在 `/workspace/.tools/pwsh`；`verify.ps1`、`perf-sample.ps1` 用 `Parser::ParseFile` 均 0 个错误（批次 2 改过 verify.ps1 后复查仍为 0），无需修改 | `post/pwsh-parse.log` |
| 5. independent-r4 / independent-r3 / audit-offline | r4：4/4（normal、archive_failed、no_clip_id、offline 均 true），exit 0；r3：2/3（`S4.new_path_no_id` 按设计为 false），exit 1；audit-offline：exit 0（离线、已变更两种都有重连入口，只发 remove(s2)）。脚本副本只复制到沙箱构建目录 `/workspace/.tools/uibuild/e2e`，仓库 `desktop/ui/e2e/` 里的三份是前几轮已提交、与审核包逐字节相同的副本，未新增 | `post/batch2/ui/independent-r4.log`、`independent-r3.log`、`audit-offline.log` 与 `u4/`、`u3/`、`offline/` |
| 6. 桌面 crate Windows 交叉检查 | 第一次尝试即通过：用 llvm-rc 外观的 zig rc 包装（`sandbox-scripts/llvm-rc-zig`，embed-resource 按「Resource Converter」识别为 LLVM-RC，调用 zig 自带资源编译器产出真实 .res，含图标、版本信息、清单），`cargo check --target x86_64-pc-windows-msvc -p valmoments-studio --tests` exit 0；库与 vmtest 同样 exit 0。只到 check 级别（不链接、不运行） | `post/batch2/win-check-studio.log`、`win-check-lib.log` |
