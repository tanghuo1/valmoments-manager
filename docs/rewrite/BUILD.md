# ValMoments Studio（Rust 重写）构建与复测

代码在 `desktop/`，旧版 Python 程序原样保留在仓库根目录（`valmoments/`、`installer/`），两者独立构建、独立安装、独立存储。

## 目录

| 路径 | 职责 |
| --- | --- |
| `desktop/crates/core` | 纯 Rust：Rational、画幅 Layout、工程 v1、可撤销编辑、模板 v1、RenderPlan、帧定位、扩展边界（EffectSpec / EventCandidate / ExternalProjectExporter） |
| `desktop/crates/library` | SQLite（WAL、外键、迁移备份还原）、差异扫描、对局关联引擎、ACLOS「无畏时刻」MatchSource、旧版迁移、检索、文件操作、缓存 |
| `desktop/crates/media` | ffprobe 探测、PlanCompiler（filter_complex）、EncoderProbe、导出执行（取消/盘满/校验/无覆盖提交）、OutputVerifier、封面 |
| `desktop/crates/jobs` | 任务队列（状态机、请求键防双击、取消、重试、重启后 interrupted） |
| `desktop/src-tauri` | Tauri 2 壳：IPC 命令、媒体协议 `vmmedia`（HTTP 范围 206/416，单次最多 2 MiB）、封面协议 `vmthumb`、后台扫描/探测/导出、目录监视、周期核对 |
| `desktop/ui` | Svelte 5 + TypeScript：素材库快剪（首页）、时间线工作台、模板成片、导出、设置、任务面板 |
| `desktop/tools/vmtest` | 测试工具：校准片生成、Media 组断言、性能判定 analyze-bench、新录像取证 livematch-watch/recheck（不进安装包） |
| `desktop/ui/e2e` | 前端交互回归（Playwright-core + 真实前端构建 + 真实解码 + 模拟后端，R1–R4、UI-02） |
| `desktop/tools/ffmpeg/build_ffmpeg_win.sh` | 随包 ffmpeg/ffprobe 静态构建（mingw 交叉编译，含所需滤镜、NVENC/AMF/MF/x264） |
| `desktop/scripts/verify.ps1` | 独立复测入口（Preflight/Core/Media/UI/Package/All/Bench/BenchAnalyze/LiveMatch/LiveMatchRecheck/GateSelfTest；-Group 是 -Suite 的别名） |
| `docs/rewrite/ledger.py` + `ledger-map.json` | 从原始 summary.json 按 case_id 生成验收台账与性能记录 |
| `desktop/tests/fixtures/valmoments` | 交接包固定样例（未修改） |
| `docs/rewrite/` | 计划原文（plan/）、台账 acceptance.csv、benchmarks.csv、进度、证据 |

## 版本锁定

- Rust：`desktop/rust-toolchain.toml`（1.101.0）+ `desktop/Cargo.lock`
- 前端：Node 22、pnpm 9、`desktop/ui/pnpm-lock.yaml`
- FFmpeg：n7.1.1 + x264 stable（脚本内固定），CI 缓存键 = 脚本哈希
- 运行时：系统 WebView2（安装器缺失时下载引导程序）

## Windows 本机构建

需要：PowerShell 7、Rust（rustup 会按 toolchain 文件安装）、Node 22 + pnpm 9、Visual Studio C++ 生成工具（MSVC）。

```powershell
# 1) 媒体工具：从 CI 产物 ffmpeg-win 下载，解压到 desktop/ffmpeg-bin（ffmpeg.exe、ffprobe.exe、LICENSE-ffmpeg.txt）
#    或在 Linux/WSL：bash desktop/tools/ffmpeg/build_ffmpeg_win.sh "$PWD/desktop/ffmpeg-bin"
# 2) 前端
cd desktop/ui; pnpm install --frozen-lockfile; pnpm run build; cd ..
# 3) 测试与打包
./scripts/verify.ps1 -Suite All
```

安装包在 `desktop/target/release/bundle/nsis/`。安装为当前用户（`%LOCALAPPDATA%\ValMoments Studio`），应用标识 `com.valmoments.studio`，数据在 `%APPDATA%\com.valmoments.studio`，WebView2 资料在 `%LOCALAPPDATA%\com.valmoments.studio`。旧版 ValMoments（`%LOCALAPPDATA%\Programs\ValMoments`、`%APPDATA%\ValMomentsManager`）不受影响，可随时回退。

## 隔离测试资料

设置环境变量 `VM_PROFILE_DIR=<目录>` 启动新版，数据库、缓存、工程、导出、WebView2 资料都写到该目录，不读写日常数据。verify.ps1 的 UI/Package 组自动使用本次 run 的独立目录。

## CI

`.github/workflows/desktop.yml`（仅 `rust-rewrite` 分支与手动触发）：ffmpeg 交叉编译 → Linux 单元测试与 Media 交叉参考 → gate-selftest（失败注入，证明放行门有效）→ Windows：前端构建、Core、Media（随包 ffmpeg）、Package（安装/启动/空闲资源/卸载/旧版不受影响）、UI（交互回归 + 真实窗口冒烟）、Bench（PLAY-01 诊断 + PERF-02/03），上传安装包与 `artifacts/verify/` → compare（新旧同机）→ ledger（生成台账）。

每个套件步骤以 verify.ps1 的真实退出码结束（0 通过 / 1 失败 / 2 环境或必测缺失）；后续步骤在前一步失败后仍执行以保留证据，但作业结论为失败。

## 前端交互回归（本机）

```bash
cd desktop/ui && pnpm install --frozen-lockfile && pnpm run build
VM_UI_DIST=$PWD/dist node e2e/run.cjs e2e-out      # Windows 用系统 Edge；Linux 需 PLAYWRIGHT_BROWSERS_PATH 下有 chromium（自动改用 WebM 样片）
```

## 沙箱（Linux aarch64）开发说明

开发期在 Linux 上跑 core/library/media/jobs 测试与 Media 组（系统 ffmpeg 7.1），结果放在 `docs/rewrite/evidence/sandbox-*`，只作交叉参考，不代替 Windows 随包工具的结果。
