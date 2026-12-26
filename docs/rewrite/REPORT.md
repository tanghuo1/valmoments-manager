# ValMoments Studio（Rust 重写）交付报告 — 2026-12-26

- 分支：`rust-rewrite`（旧版 v0.26 仍在 `main`，提交 ee1f634，未改动）
- 最近一次全绿 CI：run 51926188360，提交 caec287fef84d18b1e859d0bb3842f5d1cc04bfa（linux-tests / ffmpeg / windows / compare 四个作业全部 success）
- 安装包：CI 产物 `studio-windows`（ValMoments Studio_*_x64-setup.exe，7.61 MiB）。未做正式 Release。
- 发布状态：**HOLD — 暂不替换旧版**（必过项中仍有真机/人工项 NOT_RUN）

## 验收汇总（acceptance.csv，72 行）
PASS 40 · NOT_RUN 22 · BLOCKED 2 · DEFERRED 8 · FAIL 0

## 新旧对比（同一 CI 隔离虚拟机，compare 作业）
| 指标 | 旧版 v0.26 | 新版 Studio |
| --- | --- | --- |
| 安装包 | 34,540,275 B（32.94 MiB） | 7,977,152 B（7.61 MiB） |
| 安装目录 | 119,855,244 B（114.30 MiB） | 25,488,730 B（24.31 MiB） |
| 窗口出现（3 次，ms） | 5545 / 1843 / 866 | 119 / 67 / 69 |
| 静置 CPU | 0.078 % | 0.117 % |
| 静置私有工作集均值 | 50.8 MiB（1 进程） | 65.5 MiB（7 进程，含 WebView2） |

新版单项：查询 10k P95 5.95 ms；单片拉伸 960×720→1280×720 1732 ms、1440×1080→1920×1080 3551 ms（libx264）；三段 30 秒 5416 ms；击杀速剪 18 秒 3354 ms；PERF-02 恢复 66.3/61.6/61.4 MiB（基线 78.5），末轮峰值 353 MiB 含导出中 ffmpeg。

## 未测 / 受阻
- 真机：PLAY-01 真实计时、PLAY-04、MATCH-02/03 新录制自动匹配、GPU 编码器（NVENC/AMF/QSV/MF）、回收站删除、干净真机安装。
- 人工：UI-01..06、PLAY-02/03、预览与成片肉眼对比、试用轮次。
- BLOCKED：185 条冻结库快照不在 CI；导出耗时新旧对比（旧版无自动化入口）。

## 复跑
- Windows：`pwsh desktop/scripts/verify.ps1 -Group core|media|package|ui|bench`（结果写 artifacts/verify，含 summary.json）
- Linux：`cargo test --workspace`（desktop/）
- CI：推送 `rust-rewrite` 自动运行 `.github/workflows/desktop.yml`

## 后续
见 manual-checks.md（人工清单）、EXTENSIONS.md（VM-37..44 接口）。
