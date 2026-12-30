# Rust 重写进度（续接用）

分支：`rust-rewrite`（基于 main ee1f634 / v0.26）。新代码在 `desktop/`，旧版 Python 原样保留。

## 已完成
- crates/core：Rational、画幅 Layout、工程 v1（未知字段保留、大 PTS 字符串）、可撤销编辑 + revision、模板 v1（击杀速剪/高光回顾/残局特写）、RenderPlan（累计取整分帧/采样）、帧定位 FrameIndex、扩展边界 EffectSpec/EventCandidate。`cargo test -p vm-core` 21 项通过。
- crates/media：probe、PlanCompiler（filter_complex）、EncoderProbe、导出（临时文件、取消、盘满、校验、无覆盖提交）、OutputVerifier、封面抽帧、快速改比例。
- tools/vmtest：校准片生成（条码帧号）、Media 组 31 项（沙箱 Linux aarch64 + 系统 ffmpeg 7.1.6 全过，证据 evidence/sandbox-2026-12-26/）。注意：这不是 Windows 随包 ffmpeg 的结果，CI 需重跑。
- crates/library：SQLite v1 模式 + 迁移备份还原、对局关联引擎（MATCH-01 7 个检查点通过）、人工标记。

## 下一步
扫描/监视、旧版迁移、ACLOS 来源、检索 → jobs → src-tauri → ui → CI（ffmpeg 精简构建 + Tauri NSIS + Windows 测试）→ 台账。

## 沙箱命令
`source devtools/rust_env.sh`（项目根 devtools，/tmp 清空后先跑 rust_setup.sh）；`cd desktop && cargo test`；`VM_ALLOW_PATH_FFMPEG=1 target/release/vmtest media <work> <res>`。


## 2026-12-26 17:40 CST 收尾
- CI run 51926188360（提交 caec287f）四作业全绿：Media 34/34（内置精简 FFmpeg，启用 wrapped_avframe、pcm_s16le 后 libx264 解码校验通过），PERF-02/03 CI 通过，compare 新旧对比完成。
- acceptance.csv：PASS 40 / NOT_RUN 22 / BLOCKED 2 / DEFERRED 8 / FAIL 0；benchmarks.csv 17 项实测，其余 NOT_RUN。回填脚本 docs/rewrite/tools_fill.py。
- 证据 docs/rewrite/evidence/ci-51926188360/；报告 docs/rewrite/REPORT.md。发布状态 HOLD。
- 下一步：用户真机跑 manual-checks.md 与 verify.ps1 -Group bench；MATCH-02/03 新录制；GPU 编码器。

## 2026-12-27 第二轮修复（审核基线 737cad62，审核包在 docs/rewrite/review-round1/）
- 第一批（验收机制）：verify.ps1 重写（-Group 是 -Suite 别名；未知参数/前缀缩写/错误 Suite 在执行前拒绝；缺依赖生成完整 BLOCKED；必测清单缺项记 NOT_RUN；run-id 带随机串；Rust 测试逐条记录 TEST.*；失败注入 VM_VERIFY_INJECT）；工作流去掉 exit 0，每步真实退出码 + !cancelled() 保留证据；新增 gate-selftest 作业与 ledger 作业；台账由 docs/rewrite/ledger.py 按 ledger-map.json 从原始 summary.json 生成（删除了按编号回填的 tools_fill.py）。
- 第二批（R1–R6）：播放器快照单订阅、页面隐藏停播、片段出点逐帧停、三选关闭与带修订号保存、选中即显示且 I/O/拆分带会话令牌；迁移按原行号配对、同修订补空字段、同事务；同路径换文件另起新 ID（内容签名区分续录）、文件操作快照重核（修改时间/内容签名/媒体版本/卷与文件号）、已保存工程引用保护。
- 第三批（R7/R8）：自动保存失败可见、撤销重做也写草稿、打开时恢复三选、启动找回孤儿草稿、拒绝覆盖高版本工程；Rust 唯一画幅函数 canvas_for/aspect_label，原始比例按 DAR（含 SAR/旋转）；成片校验加 SAR 未知单列、音视频时长、首尾与每个接缝解码。
- 第四批：bench.ts 逐次记录切片与取消终态，判定移到 vmtest analyze-bench（有单测与注入自检）；LiveMatch 新增 vmtest livematch-watch / livematch-recheck 取证工具。
- 前端交互回归 desktop/ui/e2e（Playwright + 真实前端构建 + 真实解码 + 模拟后端）：基线 2/21 通过 → 修复后 24/24。Rust 复现测试 repro_round1：基线 0/4 → 修复后 4/4。
- 2026-12-27 收尾：受测提交 bb545fc1，CI run 52065354605 七个作业全绿（gate-selftest 12/12 注入被拦）；台账 PASS 13 / NOT_RUN 46 / BLOCKED 5 / DEFERRED 8 / FAIL 0（规则变严：需人工证据的项不再记 PASS）；报告 docs/rewrite/ValMoments Studio 第二轮修复交付报告.md；发布状态 HOLD。
- 2026-12-29 第三轮（审核包 review-52065354605）：S1 选中/播放分离与离线段操作；S2 待恢复草稿归档（drafts.rs）；S3 源文件身份 identity.rs + 导出四时点核对与 Windows 固定；S4 重连按时间基换算（Edit::Reconnect）；S5 迁移预检带文件身份、后端保存预检；S6 依赖只看时间线；S7 证据清单 evidence_manifest.py + ledger 只读已验证清单 + 结构化次数；S8 判定逐轮逐素材核对；S9 replace_segment 单次编辑。修复前后证据在 evidence/round3/。
- 2026-12-29 第三轮收尾：受测提交 fb021a0d，CI 52522159292 全绿；台账 PASS 13/NOT_RUN 46/BLOCKED 5/DEFERRED 8/FAIL 0；报告 docs/rewrite/ValMoments Studio 第三轮修复交付报告.md；HOLD。
- 2026-12-30 第四轮（审核包 review-52522159292）：T1 恢复旧草稿前先另存当前编辑（drafts::restore_pending、probe_session 区分读不了/损坏/新格式）；T2 导出请求 schema=2 + validate_export_request，旧任务与来源不全的任务禁止直接重试；T3 重连只登记所选文件（reconnect::resolve_target），同路径换片需确认；T4 台账按用例必需附件判定，缺件或校验失败不能 PASS 且生成器退出 3；T5 切换/取消/恢复窗口分单位统计，新增 11 种字段异常注入。前端 24 条语法弃用清零。证据 evidence/round4/。
- 2026-12-30 第四轮收尾：受测提交 d0b977a8，CI 52662786556 全绿（6 作业），台账 PASS 13/NOT_RUN 46/BLOCKED 5/DEFERRED 8/FAIL 0；报告 docs/rewrite/「ValMoments Studio 第四轮修复交付报告.md」；HOLD。
- 2026-12-30 第五轮（审核包 review-52662786556）：U1 统一打开前检查与恢复前保全磁盘草稿（vm_library::workspace，命令层只调用这里）；U2 后端写入许可 READ_ONLY（编辑、撤销重做、保存、重连、替换、恢复），只读可重试归档或另存新工程；U3 来源未核对（无引用身份且无库记录）拒绝规划，界面列出待核对素材；U4 附件按精确相对路径、同一清单与内容结构绑定；U5 PLAY 帧号与素材 ID、切换 opened/映射、阶段时刻顺序与静置间隔、重复时刻样本。证据 evidence/round5/。
- 2026-12-30 第五轮收尾：受测提交 7fd065c5，CI 52709372375 全绿（6 作业），台账 13/46/5/8/0；报告 docs/rewrite/「ValMoments Studio 第五轮修复交付报告.md」；HOLD。
