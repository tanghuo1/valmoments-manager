# 第四轮独立复测

受测 d0b977a8，运行 52662786556，首次尝试。使用临时审核副本，以下路径相对测试目录。压缩包不含安装程序、真实录像或用户库。evidence 下为复核节选，完整产物取自对应 GitHub 运行。

## 前端

在 desktop/ui 使用锁文件安装依赖，运行 pnpm run test、pnpm run check 和 pnpm run build。保留原 e2e/harness.cjs 和合成样片，把独立脚本放进 e2e，使用无界面静音配置与 VM_BROWSER 指向 Edge。执行顺序如下。

|命令|本轮退出码|说明|
|---|---:|---|
|`node e2e/run.cjs run-out`|0|40/40|
|`node e2e/audit-offline.cjs audit-offline-out`|0|离线和换片均指向 s2|
|`node e2e/independent-r3.cjs independent-r3-out`|1|未改旧脚本，空 ID 场景仍要求打开视频。参见 r3-observed.json|
|`node e2e/independent-r4.cjs independent-r4-out`|1|只读保存及异常导出失败。参见 observed.json|

新脚本只检查前端按钮和发出的命令。原生持久化、重启顺序及实际成片要另做集成测试。正确的空 ID 降级应禁播、禁导出、保留重新登记，并在登记成功后重新验证播放。

## 台账

将 repro 内的 Python 脚本放在临时源码副本根目录，完整运行产物放在 artifacts，保留作业目录。下列命令适用于第四轮基线。

```text
python docs/rewrite/ledger.py artifacts recalc d0b977a89344875e9d093db5b2272f42c64a3f26 52662786556 1 --generator d0b977a89344875e9d093db5b2272f42c64a3f26
python verify-ci.py artifacts recalc verified.json
python docs/rewrite/tools/ledger_selftest.py ledger-self.json
python audit-gate.py docs/rewrite/ledger.py gate-retest.json
python audit-ledger3.py docs/rewrite/ledger.py artifacts ledger-omission.json
python docs/rewrite/tools/check_audit_ledger3.py ledger-omission.json ledger-verdict.json
python audit-paths4.py docs/rewrite artifacts attachment-binding.json
```

末项当前退出 1，5 个场景里 3 项未正确阻断。仅在临时副本中使用项目生成器重建清单。verify-ci.py 绑定第四轮提交、产物和预期计数，不要用旧校验值判断新提交。新运行另建参数化副本，保留原脚本。

## 媒体

在独立空目录下准备 unpacked/ffmpeg/ffmpeg.exe 和 ffprobe.exe，来自本轮安装包。运行 `python media_audit.py` 后运行 `python audit-sync.py`。前者在 calibration 里生成缺失的校准输入、重写四份测试成片，后者直接读取采样，不调用扬声器。本次复用第三轮三个校准输入，独立重新编码。结果见 results.json 与 av-audit.json。
