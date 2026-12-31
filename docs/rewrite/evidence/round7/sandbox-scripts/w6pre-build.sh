source /workspace/work/env_up.sh
export CARGO_TARGET_DIR=/workspace/work/round7/w6pre/target
cd /workspace/work/round7/w6pre/src/desktop
nice -n 15 cargo build --locked --release -p vmtest > /workspace/work/round7/w6pre/build.log 2>&1; echo "exit=$?" >> /workspace/work/round7/w6pre/build.log
