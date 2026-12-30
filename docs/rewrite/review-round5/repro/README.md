# 复跑指引与证据说明

本包不含安装程序、录像、个人数据库和依赖。日志对本机绝对路径等做了脱敏。用 Windows x64、Rust MSVC 1.101.0、项目锁定的 Node/pnpm、Python 3.11 以上、同轮 FFmpeg 工具，在无个人数据的独立可写目录复跑。先按仓库说明准备依赖、UI 构建产物及桌面打包输入。TEMP/TMP 需可写。脚本按受测源码的结构编写，接口改变后仅迁移调用，不弱化行为断言。

下面 PowerShell 示例从**解压包根目录**开始。将 `$repo` 指向干净受测源码副本，`$art` 是同轮解压产物根目录。保持当前窗口，不要使用日常工程目录。需重跑时换全新输出目录。负例预期非零，逐条检查，脚本退出码不能相互覆盖。

```powershell
$repo = 'E:\review\repo'
$art = 'E:\review\artifacts'
$r = (Resolve-Path .\repro).Path
$d = Join-Path $repo 'desktop'
$docs = Join-Path $repo 'docs\rewrite'
$sha = '7fd065c51c9d045452326410c74aee6439dc1bc2'
$out = Join-Path $PWD ('recheck-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $out | Out-Null
$env:CARGO_TARGET_DIR = Join-Path $out 'target'
$env:VM_PROFILE_DIR = Join-Path $out 'profile'
$env:VM_FFMPEG_DIR = Join-Path $d 'ffmpeg-bin'
Push-Location "$d\ui"
pnpm install --frozen-lockfile
pnpm check
pnpm test
pnpm build
node e2e/run.cjs "$out\ui"
Pop-Location
Push-Location $d
cargo fmt --all -- --check
cargo test --locked --workspace -j 2
cargo clippy --locked --workspace --all-targets -j 2
cargo build --locked -j 2 -p valmoments-studio -p vmtest
Pop-Location
$vm = Join-Path $env:CARGO_TARGET_DIR 'debug\vmtest.exe'
& $vm media "$out\work" "$out\media"
& $vm search10k "$out\query"
python "$r\check-clips.py" "$env:VM_FFMPEG_DIR\ffprobe.exe" "$out\work" "$out\probe.json"
python "$r\verify-end.py" "$env:VM_FFMPEG_DIR\ffprobe.exe" "$out\work" "$out\probe-end.json"
```

额外前端检查在一次性源码副本的 desktop/ui 下执行。把包中三个 .cjs 文件复制到副本的 e2e 目录，与仓库原 harness.cjs 同目录，再运行 `node e2e/independent-r4.cjs out4`、`node e2e/independent-r3.cjs out3`、`node e2e/audit-offline.cjs outOffline`。按 observed.json 和 offline.json 判断，第三轮旧断言的兼容说明见 01。

## 追加 Rust 原生反例

```powershell
python "$r\stage-extra.py" $d "$out\extra"
Push-Location "$out\extra"
cargo test --locked --offline -j 2 -p vm-library review5_ -- --nocapture --test-threads=1
Pop-Location
python "$r\retest-bench.py" $vm "$d\tools\vmtest\src\bench.rs" "$out\bench-review.json"
```

stage-extra.py 在不存在的新目录中复制必要源码并加入测试。当前 V1～V3 预期 2 通过、3 失败、退出 101，修后原五个行为全部通过。V4 目前脚本退出 1，检查 34 个原有注入都被识别，最后三种新输入都被错误放过。若后续把新反例并入内建集合，检查测试名称去重，保证每类仍以原方式独立注入。新增覆盖不能挤掉原对照。

## 运行证据复核

若运行产物仍有效，可执行 `gh run download 52709372375 --repo tanghuo1/valmoments-manager --dir $art`，保留每个产物各自的目录。过期时使用该轮留存的原始产物，不能把包内 evidence 当完整运行目录。第六轮换对应的源码、提交、运行和尝试号。verify-ci.py 固定第五轮的版本、安装包摘要和样本规格，换版本前独立确认新值。

```powershell
python "$docs\ledger.py" $art "$out\recalc" $sha 52709372375 1 --generator $sha
python "$r\verify-ci.py" $art "$out\recalc" "$out\verified.json"
python "$docs\tools\ledger_selftest.py" "$out\ledger-self.json"
python "$r\audit-gate.py" "$docs\ledger.py" "$out\gate.json"
python "$r\audit-ledger3.py" "$docs\ledger.py" $art "$out\omission.json"
python "$docs\tools\check_audit_ledger3.py" "$out\omission.json" "$out\verdict.json"
python "$r\audit-paths4.py" $docs $art "$out\paths.json"
python "$r\audit-perf5.py" $docs $art "$out\perf-negative.json"
```

V5 使用 Windows 证据临时副本，逐次只截短一个附件并重建清单。当前脚本退出 1，控制组为真，三个负例为假。修复后控制组保留有效结果，负例应拒绝且不再标达标，四项均为真。该脚本只检查最低条件，还须人工核对受影响的行及错误原因。若改变台账结构要同步更新提取规则，不能因未读取到行就默认通过。

## 证据索引

- evidence/local-checks.json 对应版本、原始文件校验与测试汇总。rust-test.log、rust-extended.log、native-status.txt 和构建日志对应本机执行。追加测试使用独立副本，最终以 rust-extended.log 为准。
- e2e-results.json、r3-observed.json、r4-observed.json、offline.json 对应前端。media-local.json、native-media.log、probe*.json 和 search-local.json 对应本机命令行。文件名以 ci- 开头的是 CI 样本。
- run.json、jobs.json、diff.json、verified.json、ledger.json、acceptance.csv、benchmarks.csv 对应运行、复算及原表。bench-review.json、perf-negative.json 是主动注入结果。历史附件检查另存。
- SHA256SUMS.txt 核对本包内除清单本身外的文件。保留 CI 文件摘要与本地脱敏副本摘要的区别。
