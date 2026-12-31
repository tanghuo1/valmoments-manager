# 第七轮 W6 · 压力分析与台账放行互相矛盾的数据

日期：2026-12-31（Asia/Shanghai）。输入：CI run 52768434755（提交 99cb3e9a）完整产物，经 API 下载（ledger、compare、studio-windows、linux-test-results、gate-selftest），只在临时副本里变异。
修前：`/workspace/work/pre99cb` 的独立副本（99cb3e9a），新目标目录，vmtest release（Linux aarch64）。修后：开发副本，vmtest release（Linux aarch64）。

## 结论

审核包 `repro/w6-bench.py` 同一输入：修前退出 1（6 个变异全部被台账放行），修后退出 0（合法对照通过，6 个变异全部拒绝）。
另用 `sandbox-scripts/w6-verify.py` 对同一组变异逐项核对原因、退出码、原始次数、判定和行数：7/7。

| 变异 | 修前 Rust（rc / 失败用例） | 修前台账（rc / 判定） | 修后 Rust（rc / 失败用例 / 原因） | 修后台账（rc / 判定 / 原因） |
|---|---|---|---|---|
| 合法对照 | 0 / — | 0 / 达标 | 0 / — | 0 / 达标（行与修前逐字一致：峰值、恢复均值、CPU 各 3 轮） |
| 300 次切换同一素材 | 0 / — **漏检** | 0 / 达标 **放行** | 1 / PERF-02.ci /「第 1～3 轮切换与轮转表不符：目标/实际打开/画面与轮转表不符 90 条，各段实际打开次数 d×100，e×0…（轮转表每段 10 次）」 | 3 / 证据无效 ×3 / 同上（PERF-02.ci、PERF-03.ci） |
| 取消全放第一轮 | 1 / PERF-02.ci | 0 / 达标 **放行** | 1 / PERF-02.ci /「第 1 轮取消 15/5…第 2 轮取消 0/5…第 3 轮取消 0/5」 | 3 / 证据无效 ×3 /「第 1 轮取消 15 条…第 2 轮取消 0 条…（协议每轮 5 个不同的真实任务，序号 0～4）」 |
| 第二轮恢复内存 512 MiB | 1 / PERF-02.ci | 0 / 达标 **放行** | 1 / PERF-02.ci /「第 2 轮恢复内存 512.0 MiB > 300」 | 3 / 证据无效 ×3 /「第 2 轮恢复均值：摘要 62.93 MiB 与原始重算 512.00 MiB 不符；摘要判通过，但原始重算第 2 轮恢复内存 512.0 MiB > 300」 |
| 首帧实值与自报期望同改第 8 帧 | 0 / — **漏检** | 0 / 诊断达标 **放行** | 1 / PLAY-01.diag /「样本自报首帧期望第 8 帧，场景要求第 0 帧（不采信样本自定期望）；50 条首帧为第 8 帧」 | 3 / 证据无效 / 同上（正确 0/50） |
| 5 个虚构词拼 50 次查询 | 不走分析器 | 0 / 检索层达标 **放行** | — | 3 / 证据无效 /「查询序列与协议 vm-bench-protocol/2 不符：50/50 条不同（第 1 条为 'dummy0'，协议为 '三杀 芮娜\|new'）；50 条查询词不在协议词表内，50 条排序不在协议排序之内」（10k、1k 两个用例） |
| 只改摘要首帧 P95 = 4999 | 不走分析器 | 0 / 诊断达标 **放行** | — | 3 / 证据无效 /「附件 PLAY-01.diag 的结构化数值与摘要不符：p95_ms 附件 39.5 / 摘要 4999.0；摘要 P95 4999.0 与原始重算 39.5 不符」 |

所有变异：受影响的指标行仍在（行数与修前相同），判定不是「达标」，次数撤回为「未知」（证据无效时不采信摘要次数）。

## 根因

1. 合法场景与被测数据混在一起：首帧期望取样本自报的 `expect_frame`／`config.target_frame`；切换只核对每条记录内部自洽（`got == expect`、ID 映射），没有独立的轮转表，所以 300 条全指向同一素材仍「每条都对」。
2. 台账（`bench_protocol.py`）只核对总数：取消只看全程 15 个不同任务；查询序列只要求 50 条、≥5 种；恢复内存不重算阈值、不和摘要逐轮对照。
3. 摘要、分析器附件（bench-cases.json）、原始样本重算、最终 CSV 之间没有逐项一致性检查：PLAY 只比 P50 和正确次数。

## 改动

- 新增 `docs/rewrite/tools/bench-scenario.json`（协议 `vm-bench-protocol/2`）：素材 d～m、每轮播放顺序、首帧第 0 帧、切换轮转表（100 项，显式列出）、每轮 5 次取消、恢复阈值（300 MiB / 1%）、采样窗口、查询词表与排序、50 条查询序列（显式列出）、索引规模 10000/1000、容差。两端都只从这里读场景，与被测数据分开。
- 新增 `docs/rewrite/tools/bench-vectors.json`：9 个双端向量（`vectors`，Rust `inject()` 实现，期望拒绝的用例与原因关键词）与 13 个台账专属向量（`ledger_vectors`）。
- `desktop/tools/vmtest/src/bench.rs`：`include_str!` 嵌入场景与向量；PLAY 首帧期望固定取场景（自报期望不一致即报问题）、每轮顺序、文件名按场景模板、阈值取场景；新增 `rotation_problems`（第 k 条必须是序号 k，目标、读到的画面码、实际打开的素材都等于轮转表第 k 项，各段次数一致；协议 2 附件另核每次切换首帧，缺帧号也算错）；取消每轮另核序号 0～4；合格样本带协议版本与切换帧号；新增 9 个注入（加入 `INJECTIONS`）；新增测试 `w6_shared_vectors_reject_with_expected_reason`、`w6_scenario_matches_constants`、`w6_app_bench_declares_protocol_and_switch_frame`。
- `desktop/tools/vmtest/src/main.rs`：`search10k` 的查询序列、上限、索引规模、阈值取场景，并写出 `protocol`（输出其余字段不变）。
- `docs/rewrite/tools/bench_protocol.py`：常量与场景从 JSON 读；`check_search` 逐项对照协议序列（词、排序）、索引规模、声明的协议；`check_play` 对照场景首帧与顺序、拒绝自报期望；`check_perf02(play, mem, lp=None)` 轮转表、每轮取消、逐轮恢复均值与 CPU 重算（与 Rust 同算法，真实数据逐位一致），超阈值放进 `threshold_problems`（数据完整但不达标，不是证据问题）。
- `docs/rewrite/ledger.py`：分析器附件与摘要的结构化数值逐项比对；PLAY 的收到/失败/缺失与 P50/P95（metrics 与摘要文字）对照原始重算；PERF-02 逐轮恢复均值、CPU、有效性、基线、有效取消对照重算；摘要判 PASS 但重算超阈值 → 证据无效；摘要与重算一致且判 FAIL → 照常「未达标」；查询的 P50/P95 同样对照；写完 `benchmarks.csv` 后读回核对 PLAY 与查询行的分位读数（第四处），不一致退出 3；`ledger.json` 增加 `bench_protocol`、`csv_consistency_problems`。CSV 列与格式不变。
- `docs/rewrite/tools/bench_crosscheck.py`：向量逐项核对两端拒绝的用例与原因；threshold 类向量要求台账端「证据有效、阈值不达标」；合格对照两端都不能超阈值。原 41 组判定逻辑不变。
- `docs/rewrite/tools/ledger_selftest.py`：新增 13 个台账专属用例（四处一致、证据矛盾与真实超标分开、查询序列/排序/规模），原 47 个不变。
- `desktop/ui/src/lib/bench.ts`：报告写 `protocol: 'vm-bench-protocol/2'`，切换记录增加 `frame`（读到的帧号）。
- `desktop/scripts/verify.ps1`：Core 期望列表加入 3 个 W6 测试与命令层过期测试；GateSelfTest 的注入列表加入 9 个 W6 向量（CI Windows 端到端也要拒绝）。

## 历史回归（同一份产物，修前 = 99cb3e9a 副本，修后 = 开发副本）

| 项目 | 修前 | 修后 | 原有部分 |
|---|---|---|---|
| bench_crosscheck | 41/41 | 50/50（+9 个 W6 向量） | 41 组的 Rust 失败用例、退出码、threshold 标记、结论、台账第一条原因逐项相同 |
| ledger_selftest | 47/47 | 60/60（+13） | 47 项仍全部通过 |
| retest-bench | 44 行全部符合预期 | 53 行全部符合预期（+9；脚本对 3 个用例各跑两遍） | 44 行逐字相同 |
| audit-perf5 | 4/4 | 4/4 | 输出 JSON 逐字相同 |
| audit-perf6 | 13/13 | 13/13 | 输出 JSON 逐字相同 |
| audit-gate、audit-ledger3 + check、audit-paths4、check-real | 通过 | 通过 | 输出 JSON 逐字相同 |
| verify-ci | acceptance 72 行、benchmarks 50 行，normalized_diff 0 | 同左 | 重算的两份 CSV 与修前、与 CI ledger 产物逐字节相同 |
| ledger.py 完整产物重算 | exit 0 | exit 0，`evidence_problems` 与 `csv_consistency_problems` 为空 | 计数 PASS 13 / NOT_RUN 46 / BLOCKED 5 / DEFERRED 8 不变 |

对比明细：`post/batch2/regress-compare.json`；修前日志 `pre/w6-regress/`，修后 `post/batch2/regress/`。

## 全量核对（修后，cargo fmt 之后的最终一轮）

- Rust `cargo test -p vm-core -p vm-library -p vm-media -p vm-jobs -p vmtest`：running 27+1+71+1+4+2+8 = **114**，112 过、2 忽略（跨卷两项）（`post/batch2/final-rust-test.log`）。比批次 1 的 111 多 3 个 vmtest W6 测试。
- 命令层 `commands::tests`：running 12，12 过（含新的凭据过期测试）（`final-cmd-test.log`）。
- fmt、clippy correctness（core 与 workspace）：exit 0（`final-fmt.log`、`final-clippy-*.log`）。
- 前端（bench.ts 改动）：svelte-check 0 错 0 警告，构建通过，vitest 2/2，e2e 48/48（`post/batch2/ui/`）。
- Windows 交叉 check（studio、库、vmtest）：exit 0（`post/batch2/win-check-*.log`）。

## 兼容与限制

- 第六轮产物（run 52768434755）没有 `protocol` 字段、切换没有 `frame`：两端都按「未声明协议 2」处理，不核切换帧号，其余检查照常（真实数据全部通过，台账重算与 CI 产物逐字节一致）。下一次 CI 运行由 bench.ts 写出协议 2 与帧号后，切换首帧会逐条核对。**残余风险**：删掉 `protocol` 字段就能绕过切换帧号检查；如要堵住，需要在台账里按构建提交强制要求协议 2（建议在第七轮 CI 产物到手、确认新格式后再收紧）。
- PLAY 的首帧检查对所有附件都生效（`code.frame` 必须是第 0 帧，自报期望不一致即证据问题）。
- 新的阈值检查只在「摘要判 PASS」时把超标当证据矛盾；摘要判 FAIL 时照常显示未达标，不改成证据无效。
- 修改场景（素材数、轮转表、查询序列等）必须升协议版本，并同步 `bench-vectors.json` 与 `bench.ts`；`w6_scenario_matches_constants`、`w6_app_bench_declares_protocol_and_switch_frame` 会在不同步时失败。
- vmtest 只在 Linux aarch64 上以 release 构建运行；CI Windows 上的同一组注入由 GateSelfTest 覆盖，需看下一次 CI。
