# 独立复测说明

基线 fb021a0db1fb58686d11c7f49e18049ac97e4b7a。以下命令只在一次性测试副本运行。脚本会生成输出，请勿指向正式媒体库。证据目录只含报告、测试摘要、样本记录及截图，不含安装包、依赖和原始视频。

## 无需打开客户端

1. 从 GitHub Actions 下载 52522159292 的全部产物，保持各自目录，根目录命名为 artifacts。使用该提交的源码。以 Python 3 运行 `python docs/rewrite/ledger.py artifacts recalc fb021a0db1fb58686d11c7f49e18049ac97e4b7a 52522159292 1 --generator fb021a0db1fb58686d11c7f49e18049ac97e4b7a`。
2. 将本目录脚本复制至测试副本根。执行 `python verify-ci.py artifacts recalc verified.json`，独立检查文件清单、画面码、内存窗口、导出耗时与表格差异。该脚本绑定本次运行，下一次需换基线及安装包校验值。
3. 运行 `python docs/rewrite/tools/ledger_selftest.py ledger-self.json` 和 `python audit-gate.py docs/rewrite/ledger.py gate-retest.json`，当前分别 18、5 项通过。执行 `python audit-ledger3.py docs/rewrite/ledger.py artifacts ledger-omission.json`。后者仅记录对照，不会改动原始产物，查看缺件与坏件是否仍为 PASS。
4. 在另一个空测试目录下将本次安装包解出的 ffmpeg.exe、ffprobe.exe 放在 unpacked/ffmpeg 中。先运行 `python media_audit.py` 再运行 `python audit-sync.py`。本轮复用上轮生成的三条校准输入，成片重新编码。本脚本也可生成缺失输入。音频解码为内存采样，不进行扬声器播放。

## 无界面交互

在 desktop/ui 使用锁定依赖，执行 pnpm run test、check、build。保留原 e2e/harness.cjs，将 independent-r3.cjs 放到 e2e，audit-offline.cjs 已在该提交中。设置 VM_BROWSER 指向 Edge 可执行文件，使用仓库默认 headless 与 mute-audio 参数。依次运行 `node e2e/run.cjs e2e-out`、`node e2e/audit-offline.cjs offline-out`、`node e2e/independent-r3.cjs r3-out`。本轮退出码分别为 0、0、1。新增脚本只模拟重连返回的空库 ID 与待恢复记录，未对真实文件执行删除或恢复。T1 必须另补后端真实文件测试，不能仅凭前端调用证明最终落盘结果。
