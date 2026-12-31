#!/usr/bin/env bash
# 开发副本桌面命令层测试（Linux 沙箱，Tauri 用占位前端与无打包资源配置）
source /workspace/work/env_up.sh
export TAURI_CONFIG="$VM_SANDBOX_TAURI_CONFIG" VM_ALLOW_PATH_FFMPEG=1
cd $VMD
OUT=${1:-/workspace/work/round7/logs/cmd-test.log}
{ echo "# $(date -u +%FT%TZ) cargo test -p valmoments-studio --bin valmoments-studio -- commands::tests --test-threads=1"; nice -n 15 cargo test --locked -p valmoments-studio --bin valmoments-studio -- commands::tests --test-threads=1; echo "exit=$?"; } > "$OUT" 2>&1
echo done > "$OUT.done"
