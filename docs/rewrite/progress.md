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
