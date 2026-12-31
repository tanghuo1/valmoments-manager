#!/usr/bin/env bash
# ValMoments 第七轮沙箱环境一键恢复（可重放）。用法: source /workspace/work/env_up.sh
# 只依赖 /workspace 下的持久路径；/tmp 不使用。
export RUSTUP_HOME=/workspace/.rustcache/rustup
export CARGO_HOME=/workspace/.rustcache/cargo
ZIG=/workspace/.tools/zigpkg/zig
B=/workspace/.tools/bin
mkdir -p "$B"
# --- zig 包装：把 cc/c++/ar 指向 zig，过滤 zig 不认识的 rust 三元组参数 ---
cat > "$B/zcc-common" <<'ZEOF'
#!/usr/bin/env bash
# $1 = cc|c++ ; 其余为编译参数。默认目标 aarch64-linux-gnu（本机）。
mode=$1; shift
tgt=aarch64-linux-gnu
args=()
skip=0
for a in "$@"; do
  if [ $skip = 1 ]; then skip=0; t="$a"; case "$t" in
      x86_64-pc-windows-msvc|x86_64-pc-windows-gnu) tgt=x86_64-windows-gnu;;
      aarch64-unknown-linux-gnu) tgt=aarch64-linux-gnu;; esac; continue; fi
  case "$a" in
    --target=x86_64-pc-windows-*) tgt=x86_64-windows-gnu;;
    --target=aarch64-unknown-linux-gnu) tgt=aarch64-linux-gnu;;
    --target=*) ;;
    -target) skip=1;;
    -Wl,--no-undefined-version|-mfix-cortex-a53-843419) ;;
    -lgcc_s) args+=("-lunwind");;
    *) args+=("$a");;
  esac
done
[ -n "$ZCC_TARGET" ] && tgt=$ZCC_TARGET
exec /workspace/.tools/zigpkg/zig "$mode" -target "$tgt" "${args[@]}"
ZEOF
printf '#!/usr/bin/env bash\nexec %s/zcc-common cc "$@"\n' "$B" > "$B/cc"
printf '#!/usr/bin/env bash\nexec %s/zcc-common c++ "$@"\n' "$B" > "$B/c++"
printf '#!/usr/bin/env bash\nexec %s ar "$@"\n' "$ZIG" > "$B/ar"
printf '#!/usr/bin/env bash\nexec %s ranlib "$@"\n' "$ZIG" > "$B/ranlib"
# Windows 交叉：C 代码用 zig 以 x86_64-windows-gnu 编译成 COFF；资源编译器用假 windres/rc（仅 cargo check 级别）
printf '#!/usr/bin/env bash\nZCC_TARGET=x86_64-windows-gnu exec %s/zcc-common cc "$@"\n' "$B" > "$B/zcc-win"
cat > "$B/fake-windres" <<'WEOF'
#!/usr/bin/env bash
# 仅供 cargo check：生成空 COFF/res 输出，不做真实资源编译
out=""; prev=""
for a in "$@"; do case "$prev" in -o|--output|-fo) out="$a";; esac; case "$a" in -o*|/fo*) [ ${#a} -gt 3 ] && out="${a#-o}";; esac; prev="$a"; done
[ -n "$out" ] && : > "$out"; exit 0
WEOF
# Windows 资源：以 llvm-rc 的命令行外观调用 zig 自带资源编译器（resinator），embed-resource 按「Resource Converter」识别为 LLVM-RC，
# 产出真实 .res（tauri-winres 的图标、版本信息、清单），让桌面 crate 的 Windows 交叉 cargo check 跑通（第七轮批次 2）
cat > "$B/llvm-rc-zig" <<'REOF'
#!/usr/bin/env bash
for a in "$@"; do case "$a" in "/?"|"-?"|"-V") echo "OVERVIEW: LLVM Resource Converter (zig rc wrapper)"; echo "  /no-preprocess  Disable preprocessing (input already preprocessed)"; exit 0;; esac; done
out=""; in=""; prev=""; after=0
for a in "$@"; do
  if [ $after = 1 ]; then in="$a"; continue; fi
  case "$prev" in /fo|-fo|/FO) out="$a";; esac
  [ "$a" = "--" ] && after=1
  prev="$a"
done
[ -n "$out" ] && [ -n "$in" ] || { echo "llvm-rc-zig: 缺少 /fo 或输入" >&2; exit 2; }
exec /workspace/.tools/zigpkg/zig rc /:no-preprocess /c65001 /fo "$out" -- "$in"
REOF
# cc-rs 对 msvc 目标按 lib.exe 风格调用归档器（-out:X -nologo obj...）：转成 zig ar
cat > "$B/zar-win" <<'AEOF'
#!/usr/bin/env bash
out=""; objs=()
for a in "$@"; do case "$a" in -out:*|/OUT:*|/out:*) out="${a#*:}";; -nologo|/NOLOGO|-*|/*:*) ;; *) objs+=("$a");; esac; done
exec /workspace/.tools/zigpkg/zig ar crs "$out" "${objs[@]}"
AEOF
chmod +x "$B"/*
# --- 系统依赖：沙箱有 sudo+apt 时装 gcc 与 Tauri Linux 依赖（webkit2gtk-4.1 等），桌面 crate 才能在 Linux 编译/跑命令层测试 ---
# /usr 不持久，每次恢复环境都要重装（约 1–2 分钟）。设 VM_SKIP_APT=1 跳过。
if [ -z "$VM_SKIP_APT" ] && ! pkg-config --exists webkit2gtk-4.1 2>/dev/null && command -v sudo >/dev/null && sudo -n true 2>/dev/null; then
  sudo apt-get update -qq >/dev/null 2>&1
  sudo DEBIAN_FRONTEND=noninteractive apt-get install -y -qq --no-install-recommends build-essential pkg-config \
    libwebkit2gtk-4.1-dev libgtk-3-dev libsoup-3.0-dev librsvg2-dev libssl-dev file chromium fonts-noto-cjk >/dev/null 2>&1 || echo "apt 安装失败：桌面 crate 只能交叉检查" >&2
fi
if command -v gcc >/dev/null 2>&1 && [ "$(command -v gcc)" != "$B/gcc" ]; then
  # 有系统 gcc：本机编译/链接用 gcc（能正确链接系统 glib/gtk/webkit），zig 只用于 Windows 交叉
  rm -f "$B/gcc" "$B/g++"
  export PATH="$CARGO_HOME/bin:$PATH:$B"
  export CC=gcc CXX=g++ AR=ar
  unset CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER
  export VM_NATIVE_CC=gcc
else
  # 无系统编译器：zig cc 充当本机 C 编译器与链接器（桌面 crate 依赖的系统库仍缺，只能交叉检查）
  ln -sf "$B/cc" "$B/gcc"; ln -sf "$B/c++" "$B/g++"
  export PATH="$B:$CARGO_HOME/bin:$PATH"
  export CC="$B/cc" CXX="$B/c++" AR="$B/ar"
  export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER="$B/cc"
  export VM_NATIVE_CC=zig
fi
export CC_x86_64_pc_windows_msvc="$B/zcc-win" AR_x86_64_pc_windows_msvc="$B/zar-win"
export RC_x86_64_pc_windows_msvc="$B/llvm-rc-zig" WINDRES="$B/fake-windres"
export CARGO_TARGET_DIR=/workspace/.vmtarget
export CARGO_BUILD_JOBS=2
export CARGO_INCREMENTAL=0
export P=/workspace/projects/12a20d23-139d-4091-98fc-1b0513ac02a9
export VMD=$P/ValMoments/desktop
# 低优先级
renice -n 15 $$ >/dev/null 2>&1 || true
# 桌面 crate 在 Linux 沙箱编译：前端产物用占位目录、去掉打包资源（ffmpeg.exe 等只在 Windows 打包时存在），不改仓库文件
mkdir -p /workspace/work/round7/dummy-dist
[ -f /workspace/work/round7/dummy-dist/index.html ] || echo '<!doctype html><title>sandbox</title>' > /workspace/work/round7/dummy-dist/index.html
export VM_SANDBOX_TAURI_CONFIG='{"build":{"frontendDist":"/workspace/work/round7/dummy-dist"},"bundle":{"active":false,"resources":null}}'
# rust-toolchain.toml 固定 1.101.0：Windows 交叉检查需要该工具链自己的 x86_64-pc-windows-msvc 标准库
rustup target list --installed --toolchain 1.101.0 2>/dev/null | grep -q x86_64-pc-windows-msvc || rustup target add x86_64-pc-windows-msvc --toolchain 1.101.0 >/dev/null 2>&1
