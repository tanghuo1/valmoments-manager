#!/usr/bin/env bash
# 前端核对：同步 desktop/ui 到 /workspace/.tools/uibuild（不在仓库里装依赖），按锁文件安装（--ignore-scripts），
# svelte-check、vite build、vitest、e2e（Playwright 自带 chromium，装在 /workspace/.tools/pw），以及审核包历史脚本。
# 用法：bash /workspace/work/ui_e2e.sh <输出目录>
set -u
OUT=${1:-/workspace/work/round7/ui}
mkdir -p "$OUT"
R=/workspace/projects/12a20d23-139d-4091-98fc-1b0513ac02a9/files/review6/repro
python3 /workspace/work/ui_sync.py
cd /workspace/.tools/uibuild
export PLAYWRIGHT_BROWSERS_PATH=/workspace/.tools/pw
[ -d node_modules ] || pnpm install --frozen-lockfile --ignore-scripts > "$OUT/install.log" 2>&1
[ -d /workspace/.tools/pw/chromium_headless_shell-1148 ] || node node_modules/playwright-core/cli.js install chromium > "$OUT/pw-install.log" 2>&1
run() { local n=$1; shift; { echo "# $(date -u +%FT%TZ) $*"; nice -n 10 "$@"; echo "exit=$?"; } > "$OUT/$n.log" 2>&1; }
run ui-check ./node_modules/.bin/svelte-check --tsconfig ./tsconfig.json --fail-on-warnings false
run ui-build ./node_modules/.bin/vite build
run ui-test ./node_modules/.bin/vitest run
run e2e node e2e/run.cjs "$OUT/e2e"
cp "$R"/*.cjs e2e/ 2>/dev/null
run independent-r4 node e2e/independent-r4.cjs "$OUT/u4"
run independent-r3 node e2e/independent-r3.cjs "$OUT/u3"
run audit-offline node e2e/audit-offline.cjs "$OUT/offline"
echo done > "$OUT/.done"
