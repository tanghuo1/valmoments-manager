# 第六轮复跑指引

从解压包根目录打开 PowerShell，使用 Python 3.11+、Rust MSVC 1.101.0 及项目约定的 Node/pnpm。在全新受测副本中操作，不要指向日常工程。按仓库构建脚本准备桌面打包资源、FFmpeg、FFprobe 和许可证，工具与本次 ffmpeg-win 产物一致。使用普通本机账户可写、支持硬链接的临时目录。下例改前三个路径即可。每条命令检查输出数量、退出码和理由。额外反例修前非零是预期现象。

## 原版

```powershell
$repo = 'E:\review\repo'
$art = 'E:\review\artifacts'
$out = 'E:\review\fresh-run'
$r = (Resolve-Path .\repro).Path
$d = Join-Path $repo 'desktop'
$docs = Join-Path $repo 'docs\rewrite'
$t = Join-Path $docs 'tools'
$sha = '99cb3e9aeed7c61c273b6c1f9bab89b9c0ed802e'
New-Item -ItemType Directory -Path $out -ErrorAction Stop | Out-Null
$env:TEMP = (New-Item -ItemType Directory -Path "$out\tmp").FullName
$env:TMP = $env:TEMP
$env:CARGO_TARGET_DIR = "$out\original-target"
$env:VM_FFMPEG_DIR = "$d\ffmpeg-bin"
$env:VM_PROFILE_DIR = "$out\profile"
$env:CARGO_BUILD_JOBS = '2'
Push-Location "$d\ui"
pnpm install --frozen-lockfile --ignore-scripts
.\node_modules\.bin\vite.cmd build
.\node_modules\.bin\vitest.cmd run
.\node_modules\.bin\svelte-check.cmd --tsconfig ./tsconfig.json --fail-on-warnings false
node e2e/run.cjs "$out\ui"
Get-ChildItem -LiteralPath $r -Filter '*.cjs' | ForEach-Object {Copy-Item -LiteralPath $_.FullName -Destination "e2e\$($_.Name)"}
node e2e/independent-r4.cjs "$out\u4"
node e2e/independent-r3.cjs "$out\u3"
node e2e/audit-offline.cjs "$out\offline"
Pop-Location
Push-Location $d
cargo fmt --all -- --check
cargo test --locked -p vm-core -p vm-library -p vm-media -p vm-jobs -p vmtest -- --test-threads=2
cargo test --locked -p valmoments-studio --bin valmoments-studio -- --test-threads=1
cargo build --locked -p valmoments-studio -p vmtest
cargo clippy --locked --workspace --all-targets -- -D clippy::correctness
cargo build --locked --release -p vmtest
Pop-Location
$vm = "$env:CARGO_TARGET_DIR\debug\vmtest.exe"
& $vm media "$out\work" "$out\media"
python "$r\check-clips.py" "$d\ffmpeg-bin\ffprobe.exe" "$out\work" "$out\probe.json"
python "$r\verify-end.py" "$d\ffmpeg-bin\ffprobe.exe" "$out\work" "$out\probe-end.json"
1..3 | ForEach-Object { & "$env:CARGO_TARGET_DIR\release\vmtest.exe" search10k "$out\query-$_" }
```

历史 r3 空 ID 断言与当前预期不同，须查看实际 IPC 和 r4 对照。原版 89+3 项通过。若出现访问被拒绝，请先验证测试目录允许硬链接。首次失败日志单列在 evidence，正常权限结果以 rust-local.log 和 desktop-local.log 为准。

## 追加反例

```powershell
python "$r\stage-six.py" $d "$out\extra"
$env:CARGO_TARGET_DIR = "$out\additional-target"
Push-Location "$out\extra"
cargo test --locked -p vm-library --lib review6_ -- --nocapture --test-threads=1
cargo test --locked -p valmoments-studio --bin valmoments-studio review6_rc -- --nocapture --test-threads=1
Pop-Location
```

stage-six.py 仅复制到不存在的新目录，并在测试模块插入随包片段。必须使用新的目标目录，避免 Cargo 误用缓存出现 0 项。当前库 1 过、5 失败、1 个跨卷项默认忽略，命令 1 过、3 失败。修后正常对照和负例都应达到预期。W1 如改为更早识别冲突，需要调整入口断言，同时保留“原字节、可恢复草稿、正常另存”三项必验。W3 锁定用例检查实际锁定日志，提前拒绝写盘可以接受。跨卷仅当另一卷存在可写临时目录时，设置 `VM_REVIEW_VOLUME` 为该目录，在 extra 内执行 `cargo test --locked -p vm-library --lib review6_cross_volume_db_rollback -- --ignored --nocapture`。本机卡在建目录，未将该运行计作产品失败。

## 台账及故障注入

需同一次运行的完整产物。若仍有效可执行 `gh run download 52768434755 --repo tanghuo1/valmoments-manager --dir $art`。保留每个产物原目录。包内 evidence 为节选，不是完整安装包或产物目录。以下在原 PowerShell 会话执行，$vm 仍指向原版工具。测试脚本的占位故障注入只允许在临时副本运行。

```powershell
python "$docs\ledger.py" $art "$out\recalc" $sha 52768434755 1 --generator $sha
python "$r\verify-ci.py" $art "$out\recalc" "$out\verified.json"
python "$r\check-real.py" $art "$out\verified.json" "$out\real.json"
python "$t\ledger_selftest.py" "$out\self.json"
python "$r\audit-gate.py" "$docs\ledger.py" "$out\gate.json"
python "$r\audit-ledger3.py" "$docs\ledger.py" $art "$out\omission.json"
python "$t\check_audit_ledger3.py" "$out\omission.json" "$out\verdict.json"
python "$r\audit-paths4.py" $docs $art "$out\paths.json"
python "$r\audit-perf5.py" $docs $art "$out\perf5.json"
python "$t\audit_perf6.py" $docs $art "$out\perf6.json"
python "$r\retest-bench.py" $vm "$d\tools\vmtest\src\bench.rs" "$out\bench.json"
python "$t\bench_crosscheck.py" $vm "$d\tools\vmtest\src\bench.rs" "$out\cross.json"
python "$r\w6-bench.py" $vm "$out\w6-bench.json" $docs $art
```

最后一条在临时副本变异，修前应退出 1，正对照有效，六个异常误放行。脚本按当前格式提取，修后须另核对受影响指标行仍存在且判定正确。verify-ci.py 与 check-real.py 绑定本轮摘要和样本规格，换轮次要先独立核定预期值。

证据索引见 evidence/local-checks.json。review6-lib.log 和 ex-command.log 为实际追加失败记录，w6-bench.json 为新增故障注入，real.json 为未变异的独立核验。媒体结果、FFprobe、性能样本及 UI 交互均按来源分开。机器路径脱敏，包内 SHA256SUMS.txt 校验除清单自身外的所有文件。
