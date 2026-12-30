# ValMoments Studio 第六轮修复交付报告

日期 2026-12-30。分支 `rust-rewrite`。发布结论：**HOLD**（V1～V5 已按审核方案修复并有修前失败、修后通过的证据；真机、GPU、人工、真实素材与安装升级回退仍缺，不建议在唯一真实工程上试用）。

## 1. 版本与运行

| 项 | 值 |
|---|---|
| 受测代码提交 | `99cb3e9aeed7c61c273b6c1f9bab89b9c0ed802e` |
| GitHub Actions | run `52768434755`，第 1 次尝试，https://github.com/tanghuo1/valmoments-manager/actions/runs/52768434755 ，6 个作业全部成功（linux-tests、gate-selftest、ffmpeg、windows、compare、ledger） |
| 中间提交 | `ce20e286`（run `52761106201`）：Windows Core 1 项失败（见 §2 V1 第 4 点），据此修正后才有上面的受测提交。该运行的 compare 作业成功，最小化挂起对照数据作为第二组重复测量保留 |
| 基准（修前） | 第五轮受测 `7fd065c51c9d045452326410c74aee6439dc1bc2`（独立副本，不在日常目录） |
| 文档提交 | 本报告所在提交（只改 docs，见提交说明），报告 SHA 以 `git hash-object` 为准 |

执行环境说明：我连不到用户本机的 Rust MSVC 环境，本轮编译与测试在两处完成——Linux 沙箱（Rust 1.101.0，本地全量单测、前端检查与交互测试、审核包脚本），以及 GitHub Actions 的 Windows MSVC（同一提交的 fmt、clippy、全部 Rust 测试、命令层实测、原生媒体、打包安装、UI、Bench、对照与台账）。Windows 桌面命令层测试只能在 Windows 上运行（Linux 沙箱缺 WebKitGTK），沙箱里只做了 Windows 目标交叉编译检查。

## 2. V1～V5 修复

### V1（P0）恢复草稿后保存可能覆盖另一个工程

- **根本原因**：恢复时从 projects 表取原路径直接绑定，保存只拦「更高格式版本」，从不核对磁盘上的文件是不是草稿当初基于的那一份；桌面命令另有一份重复的写盘逻辑，同样不核对。
- **修复**（`crates/library/src/workspace.rs`，`src-tauri/src/commands.rs` 的 `save_project_inner` 改为只调用它）：
  1. 统一保存服务 `save_detailed`：按钮、Ctrl+S、指定路径、关闭时保存、另存、各种恢复后的保存都走它。
  2. 每个会话记 `Baseline`（规范路径、工程 ID、内容 SHA-256、文件身份）；自动保存同时写 `<id>.base.json` 记录「这份草稿基于哪一份文件」（`drafts.rs`）。
  3. 崩溃找回 `open_session_draft`：只有原路径上仍是同一工程 ID、且内容摘要与草稿记录的基准一致时才绑定；异 ID、外部修改（含保持时间戳）、坏 JSON、新格式、路径丢失、旧草稿无基准记录 → 不绑定，记 `conflict` 原因，草稿保留，可继续编辑、导出、另存为新工程。界面显示原因，保存按钮禁用，Ctrl+S 不发保存（后端同样拒绝 `SAVE_CONFLICT`）。
  4. 提交时再核对：同目标串行；覆盖基准文件前核对摘要、先把旧文件备份到草稿目录 `replaced/`（保留最近 5 份），替换前再核对一次；新目标用硬链接「不覆盖」落盘，抢先出现的文件不被覆盖（`SAVE_EXISTS`）；数据库登记失败 → 还原文件（备份回滚或删除新建文件），会话保持未保存、草稿保留；全部成功后才标记已保存、清理本会话草稿。
  5. Windows CI 在中间提交暴露：首次保存时目标不存在，规范化得到短名写法（`RUNNER~1`），文件建好后是长名写法，第二次保存被误判为新目标。修正为成功后按实际规范路径记基准，并用「卷号 + 文件号」识别同一文件；新增 `v1_second_save_with_noncanonical_new_path`（Linux 上用含 `..` 的写法复现同类差异）。
- **修前后**：审核包 `stage-extra.py` 在 7fd065c5 副本：2 通过、3 失败、退出 101（`evidence/round6/before/before-extra.log`）。修后：五个行为全部通过、退出 0（`after/after-extra.log`；draft-extra、flow-extra 原样追加，reconnect-extra 按新接口迁移，见下）。
- **新增回归**：`v1_restored_draft_never_overwrites_a_changed_target`（5 种改动 × 原字节、projects 映射、草稿可找回、dirty、重启、另存后可重开）、`v1_target_replaced_after_restore_and_same_name_save_as`、`v1_write_or_register_failure_restores_file_and_retry_succeeds`（写后登记失败、数据库触发器失败、解除后重试、旧文件备份）、`v1_concurrent_saves_only_one_wins`、上面的短名用例；审核包 draft-extra、flow-extra 两组也并入仓库测试。命令层 `cmd_v1_restored_draft_does_not_overwrite_other_project`（真实 AppState + SQLite，调用 `open_autosave_inner`/`save_project_inner`，含同 ID 对照）在 Windows CI 通过（`evidence/round6/ci-52768434755/core.cmd_test.log`）。前端 `V1.conflict_blocks_overwrite`。U1/U2 原有用例全部保留并通过。

### V2（P1）重连登记失败留下半完成记录

- **根本原因**：旧行让位、插入新行、回填 superseded_by、清缓存是 4 条独立语句，没有事务；命令层先改库、后改工程，工程编辑失败时库已变。
- **修复**：`db::with_savepoint`；`reconnect::resolve_target_with` 把全部写入与调用方的工程编辑放进同一保存点，任一步失败整体回滚；提交前再核对候选文件身份；普通扫描（`scan.rs` 换片分支）复用同一保存点做法。命令层在保存点内应用 `Edit::Reconnect`，库写失败则工程不变，工程编辑失败则库回滚；索引刷新在成功后标记。新素材不继承原记录的收藏、标签与对局。
- **证据**：审核用例 `review5_reconnect_register_failure_must_roll_back` 修前失败、修后通过。新增 `v2_every_failure_point_rolls_back_and_retry_is_clean`（旧行让位、插入、回填、缓存、调用方后续步骤 5 个失败点；完整 clips/annotations/cache 对比；重开数据库再核对；解除后重试只新增一条且关联正确；重放不新增）、`v2_scan_replace_rolls_back_as_a_unit`，命令层 `cmd_v2_v3_reconnect_token_and_rollback`（数据库触发器失败时库与工程修订号、素材 ID 都不变）。

### V3（P1）确认 B，实际登记了 C

- **根本原因**：确认是裸布尔，没绑定「确认的是哪一个文件」。
- **修复**：`reconnect::Confirm`（记录 ID、媒体版本、路径键、候选文件完整身份、差异类型）。`resolve_target(.., Option<&Confirm>)`：确认对象与此刻的记录或候选不一致 → 重新返回 `Stale` 和新的确认对象，不写库。命令层把确认对象存为一次性凭据（绑定工程 ID、修订号、素材 ID、路径，10 分钟过期，用后即删，重启失效），前端只回传凭据；旧参数 `confirm_replace=true` 不再越过核对。探测前后各取一次文件身份，不一致则不用这次探测结果。
- **接口迁移（旧断言 → 新断言）**：审核用例 `resolve_target(.., true)` → 传回 `Stale` 给出的确认对象；两例断言不变（B 的确认用于 C → 仍 `Stale`、库不变；登记失败 → 原记录不变）。
- **证据**：审核用例修前失败、修后通过；新增 `v3_confirmation_is_bound_to_one_candidate`（同大小同时间仅改内容、跨素材、合法确认一次成功）；命令层 A→B→C、跨素材、凭据重放；前端 `V3.confirm_token_bound_to_candidate`（文件在确认后又变 → 再确认一次，三次调用凭据为 无/t1/t2，从不发裸 true）。

### V4（P1）压力窗口与取消任务计数

- **修复**（`tools/vmtest/src/bench.rs`）：统一窗口覆盖检查 `coverage`（时刻唯一、首尾距边界 ≤2.5 秒、相邻间隔 ≤2.5 秒、每点有内存值），用于基线、三轮恢复和三轮压力窗（压力窗时长按实际标记，不写死 90 秒）；原始采样时间倒退即拒绝；15 次取消必须是 15 个不同任务实例。原有更严的 60 秒窗口要求保留，最大间隔由 3 秒收紧到 2.5 秒。
- **新增注入**（与原 34 个并存，名称不重复）：`half_tail_missing`、`repeated_job_ids`、`coincident_stress_points`、`stress_head_missing`、`recovery_inner_hole`、`samples_out_of_order`；合法对照 `v4_legal_variants_still_pass`（20 秒短压力窗、0.6/1.4 秒抖动）。
- **证据**：`retest-bench.py` 修前 35/38、退出 1（三种新输入全部放过）；修后 44/44、退出 0（`round6/before|after/bench-*.json`）。本轮真实 CI 数据仍判通过（PERF-02 恢复 63.7/62.9/59.8 MiB，压力峰值 163.3/366.7/181.8 MiB）。

### V5（P1）台账给残缺附件判达标

- **修复**：新增 `docs/rewrite/tools/bench_protocol.py`（协议 `vm-bench-protocol/1`：ceil 位分位数、1 Hz、边界与间隔 2.5 秒、舍入容差 0.05 ms/0.1 MiB），`ledger.py` 对 play01-diag、search10k、perf02-memory、perf01-idle 从原始逐条记录重算（不采信摘要宣称的样本数），与摘要冲突也算无效；因证据问题被撤销的通过在性能表判为「证据无效（不能判定）」，次数改为「未知」，与真实测得的「未达标」区分；混入别的提交、运行或重试的清单也非零退出。`TEST.*` 日志核对从只认 `core.test.log` 推广到所有 `*.test.log`。
- **两端同一套样本**：`tools/bench_crosscheck.py` 把 vmtest 生成的合格样本与全部 40 种注入同时交给 vmtest 和台账，CI gate-selftest 41/41 一致。
- **证据**：`audit-perf5.py` 修前 1/4、修后 4/4；扩展脚本 `tools/audit_perf6.py`（重复、少一条、重排合法、非数值、摘要篡改、合法舍入、内存乱序、空闲截短、跨运行清单）修前对 7fd065c5 台账退出 1，修后 13/13，并接入 CI ledger 作业（本次 13/13）。台账自检 45 → 47 项（新增两项反例；`u4_perf_ok`、`u4_pkg_ok` 的合格对照换成协议合格样本；`t5_query_from_structured` 的 48/50 查询由 PASS+空附件改为 FAIL，断言的次数不变）。
- 完整证据正对照：用 v1 修复后的台账重算第五轮 run 52709372375，两张表与原 CI 逐字节相同。

### 文档更正

第五轮报告里的 `cargo test -p vm-library workspace identity drafts` 会因多余参数退出 1，已改为 `cargo test --locked -p vm-library`。

## 3. A～D 执行情况

| 计划 | 本轮实际完成 | 未完成与原因 |
|---|---|---|
| A 素材库与检索 | 查询层 CI：10k P50 6.39 / P95 7.80 ms，1k 0.64 / 0.80 ms（同一 50 条固定序列）；词序、space、4K 误判已有 `data04_terms`；旧请求丢弃由 E2E R1 覆盖；台账对检索附件按协议重算 | 用户输入到画面可见的 request_id 全链路计时未做（需在真实窗口埋点并分离 IPC 与渲染）；185 条冻结快照、MATCH-02/03 需用户授权样本与真机 |
| B 草稿与工作台 | 保存/恢复统一服务及上表回归；替换→撤销→重做→保存重开闭环并入仓库；重连失败、取消、重放与冲突提示（「原文件已变化」「草稿仍保留」「另存为新工程」） | UI-01～06、PLAY-01～04 需专用机与真实窗口录屏 |
| C 拉伸与导出 | Windows 原生媒体 57/57（真实拉伸、30 秒 1,800 帧、模板、变体、同名、晚起声、取消、磁盘满模拟等） | 旧版同机同参数交替对照与 105% 判定未做；GPU 编码器、双播放器人工回看未做 |
| D 轻量与内存 | 见 §6。对「最小化后内存仍高」做了单变量实验：最小化时 WebView2 控制器设不可见并 TrySuspend，还原时恢复（`src-tauri/src/memtrim.rs`，`VM_HIDDEN_SUSPEND=0` 关闭）。同一安装包交替 5 对，两次独立运行结果一致，已默认开启 | 还原后只核对了渲染进程内存回升（8.8 MiB 左右），没有自动核对画面、滚动位置、声音与编辑状态；VM-34 安装升级回退未做；Clippy 警告未清理 |

## 4. 修改的模块

- `desktop/crates/library/src/workspace.rs`：Baseline、SaveError、`save_detailed`、`open_session_draft` 冲突判定、目标串行与备份。
- `desktop/crates/library/src/drafts.rs`：草稿基准记录 `write_session_base`/`read_session_base`。
- `desktop/crates/library/src/reconnect.rs`、`db.rs`（`with_savepoint`）、`scan.rs`：保存点、确认对象。
- `desktop/src-tauri/src/commands.rs`：`save_project_inner`、`open_autosave_inner`、`reconnect_media_inner`、`PendingConfirm`、命令层测试；`state.rs`、`main.rs`、`memtrim.rs`、`Cargo.toml`（webview2-com 0.39、windows-core 0.62，均为 Cargo.lock 里已有版本）。
- `desktop/ui`：`api.ts`（confirmToken）、`Workbench.svelte`（冲突提示、凭据确认）、`types.ts`、`e2e/harness.cjs`、`e2e/run.cjs`（V1、V3）。
- `desktop/tools/vmtest/src/bench.rs`；`desktop/scripts/verify.ps1`（命令层测试与必测项）。
- `docs/rewrite/ledger.py`、`tools/bench_protocol.py`、`bench_crosscheck.py`、`audit_perf5.py`、`audit_perf6.py`、`ab_summary.py`、`ledger_selftest.py`、`ledger_map_gen.py`、`ledger-map.json`；`.github/workflows/desktop.yml`。

## 5. 测试结果与复跑命令

| 范围 | 结果 |
|---|---|
| Windows CI Core | 104/104（含 Rust 逐条与命令层 2 项）；fmt、clippy（correctness）通过 |
| Windows CI Media / Package / UI / Bench | 57/57、16/16、58 PASS + 7 NOT_RUN、11 PASS + 2 NOT_RUN |
| 沙箱 Rust | vm-core 27、vm-library 49+1+4、vm-jobs、vmtest 5 等全部通过；fmt 无差异 |
| 前端 | svelte-check 0 错 0 警告；构建成功；交互 44/44 |
| 审核包脚本 | independent-r4 通过；audit-offline 通过；independent-r3 仍 2/3（空 clip_id 按 U3 设计拒绝播放，已由 r4 `no_clip_id` 验证警告并可重试，原输出保留） |
| 台账 | 自检 47/47；audit-gate、audit-ledger3、audit-paths4 通过；audit-perf5 4/4；audit-perf6 13/13；交叉核对 41/41；本地用同一产物复算两张表与 CI 逐字节相同 |

复跑（在干净检出的 `desktop/` 下）：

```
cargo fmt --all -- --check
cargo test --locked -p vm-core -p vm-library -p vm-media -p vm-jobs -p vmtest -- --test-threads=2
cargo test --locked -p valmoments-studio --bin valmoments-studio -- commands::tests --test-threads=1   # 仅 Windows
# cargo 只接受一个过滤词，四组分别运行：
cargo test --locked -p vm-library review5_ ; cargo test --locked -p vm-library v1_ ; cargo test --locked -p vm-library v2_ ; cargo test --locked -p vm-library v3_
cd ui && pnpm install --frozen-lockfile && pnpm check && pnpm build && node e2e/run.cjs out
python docs/rewrite/review-round5/repro/retest-bench.py <vmtest> desktop/tools/vmtest/src/bench.rs out.json
python docs/rewrite/tools/bench_crosscheck.py <vmtest> desktop/tools/vmtest/src/bench.rs out.json
python docs/rewrite/tools/ledger_selftest.py out.json
python docs/rewrite/tools/audit_perf6.py docs/rewrite <产物目录> out.json
python docs/rewrite/ledger.py <产物目录> out 99cb3e9aeed7c61c273b6c1f9bab89b9c0ed802e 52768434755 1
```

修前对照：`python docs/rewrite/review-round5/repro/stage-extra.py <7fd065c5 的 desktop> <新目录>`，再在新目录运行 `cargo test --offline -p vm-library review5_ -- --test-threads=1`，应 2 通过 3 失败。

## 6. 体积、内存、CPU、速度（同一 CI 虚拟机，空库）

| 项 | v0.26 | Rust 第六轮 |
|---|---:|---:|
| 安装包 | 34,540,275 字节（32.94 MiB） | 8,059,614 字节（7.69 MiB） |
| 基础安装目录 | 119,855,244 字节（114.30 MiB） | 25,714,522 字节（24.52 MiB） |
| 窗口出现（3 次） | 5322/1503/1013 ms | 108/63/79 ms |
| 前台空闲私有工作集 | 51.4 MiB | 65.7 MiB |
| 最小化 | 26.5 MiB | 20.6 MiB |
| 还原后 | 17.5 MiB | 37.0 MiB |
| 前台空闲 CPU | 0.065% | 0.254%（虚拟机波动大，上轮 0.137%） |

最小化挂起单变量对照（同一安装包交替 5 对，中位数，关闭 → 开启）：最小化 65.4 → 33.3 MiB（−32.0），还原后 46.9 → 31.8 MiB，前台 68.2 → 68.1 MiB（无变化），最小化 CPU 0.104% → 0.052%。中间提交的运行独立重复一次：65.2 → 33.5 MiB。下降来自 WebView2 渲染、GPU、工具与浏览器进程（最小化时合计由约 58 MiB 降到约 4 MiB），主进程不变。前台空闲内存仍比旧版高约 14 MiB，本轮没有找到同条件下有效的前台优化，保留为 D 的下一项。

检索见 §3。点击到正确首帧诊断 50/50，P50 33.7 ms、P95 39.5 ms。导出中位数（各 5 次，libx264）：单片 a 2.165 s、单片 b 4.491 s、手动 30 秒 7.136 s、模板 18 秒 4.511 s；比第五轮慢，同一 CI 不同虚拟机波动，且无旧版同机对照，不能判 105%。

## 7. 台账与性能表

由 CI ledger 作业从本次运行证据生成：72 项 PASS 13 / NOT_RUN 46 / BLOCKED 5 / DEFERRED 8 / FAIL 0；性能表 50 行中 18 行有结果、32 行 NOT_RUN；已验证证据文件 370 个，证据与清单问题 0。DATA-03、DATA-06、VM-25、VM-19、VM-23、PERF-02、VM-33 的必过子项已加入 V1～V4 的测试，重开后仍通过。文件：`docs/rewrite/acceptance.csv`、`benchmarks.csv`（与 `evidence/round6/ci-52768434755/` 中 CI 产物相同）。

## 8. 安装包与证据

- `ValMoments_Studio_0.1.0_x64-setup.exe`，8,059,614 字节，SHA-256 `a0f87f426c1de98b29f03753805c64611b8b9eb2c274d57dcb8ef72f131e6fbe`（run 52768434755 的 studio-windows 产物，只作测试，不是正式发布）。
- 证据：`docs/rewrite/evidence/round6/`（before、after、ci-52768434755、ab-summary-run52761106201.json）；审核包副本 `docs/rewrite/review-round5/`。

## 9. 未完成与剩余风险

- 真机与人工：MATCH-02/03、UI-01～06、PLAY-01～04、GPU 编码、185 条冻结库、VM-34 安装升级回退、双播放器回看。需要用户的 Windows 真机按 `manual-checks.md` 操作并回传原始记录。
- 内容签名只采样 64～128 KiB 区间：同大小、同修改时间、同文件号且只改其他位置的文件无法识别（V3 的同大小同时间用例改的是采样区内的字节）。
- 保存核对与替换之间仍有极短的时间窗；新目标依赖硬链接「不覆盖」，FAT/exFAT 等不支持硬链接的盘会报错而不是覆盖（安全但需要换位置）。
- 最小化挂起：还原后画面、滚动、声音与编辑状态没有自动核对；播放中最小化时 WebView2 会拒绝挂起（不影响播放）。如真机出现还原白屏，可设 `VM_HIDDEN_SUSPEND=0` 关闭。
- 命令层测试用固定探测结果代替 ffprobe；ACL 拒绝写入、真实断电仍是模拟。
- Clippy 仍有非正确性警告未清理。

## 10. 下一轮审核建议重点

1. V1：在 Windows 上换盘、短名/长名、网络盘、只读盘、并发两个窗口保存同一工程；`replaced/` 备份的保留与恢复。
2. V2/V3：凭据过期、重启后旧凭据、探测期间换片、跨工程使用；扫描与重连并发。
3. V4/V5：协议参数（2.5 秒、容差）的合理性；`bench_protocol.py` 与 `bench.rs` 是否还有未同步的规则。
4. 最小化挂起后的还原体验与长时间最小化稳定性。
