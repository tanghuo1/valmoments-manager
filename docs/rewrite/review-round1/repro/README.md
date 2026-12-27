# 复现包说明

本目录含合成校准片及本次复测脚本。用于测试副本。不要从用户素材目录运行。脚本按审核版本的按钮名和 IPC 结构编写。修复后如修改了弹窗、交互或 IPC，请同步更新相应定位和断言。

## 前端复现

在独立测试目录解压，使用已构建的 desktop/ui/dist。将当前目录切到 repro，确保 Node.js 可加载 playwright，并已安装 Microsoft Edge。若系统的 Edge 路径不同，设置 VM_EDGE。以下仅给出示意路径，替换为审核构建的位置。

~~~powershell
$env:VM_UI_DIST = 'E:\checkout\desktop\ui\dist'
node ui-audit.cjs
node ui-close2.cjs
node ui-mismatch.cjs
~~~

- ui-audit 打开合成片，记录宽窗和窄窗按钮、时长与图片。预期总长 33 秒，五个 disabled 值为 false。
- ui-close2 模拟 1 秒截取、未保存关闭、取消和存储失败。预期出点后停止，取消和失败时均无 destroy。若已改为三选弹窗，分别断言三个动作。
- ui-mismatch 使用不同时间基，拦截对工程 B 的区间提交。预期不会把 A 的 resolve_frame 结果直接交给 B，离开素材库后隐藏视频应暂停。

脚本生成的是观测结果。进程返回 0 只说明采集完成。按上述条件复核 JSON，并把每条要求转成项目的失败断言。脚本使用真实前端资源与合成视频，拦截网络请求，仅提供本地资源，模拟 Tauri 命令和窗口事件。截图中的空封面由未接入缩略图服务导致，不作为缺陷。请另测真实客户端。

## 独立媒体复算

在单独的 repro 副本内准备 unpacked/ffmpeg/ffmpeg.exe 和 ffprobe.exe。使用本次 CI 的 ffmpeg-win，按下面顺序执行。会在测试目录写入并重建已知的合成文件名。不要复制任何真实素材进去。

~~~powershell
python media_audit.py
python barcodes.py
~~~

media_audit 使用 60 fps 合成输入、几何标记和不同亮度片段，按对应的单片及三段计划调用 FFmpeg 并读回像素。检查 600、1800、1080 和 1740 帧，四角、圆形宽高比、像素比例和各帧来源。该脚本绕过 Rust 的工程、模板与队列代码，不能用它代替集成测试。barcodes 生成 10 段含片号的 1080p60 校准录像，可另供 Studio 内置诊断使用。运行原生诊断时须使用单独测试资料，禁用旧库导入。

## 证据范围

上层 evidence 保存了本轮结果。脚本为交付仅改了本机特定的依赖和构建路径写法。library-experiment.diff 来自独立副本。它仅证明 R1 的状态绑定方向，正式实现须改成单订阅并验证旧回包。请保留原始记录，复跑生成新批次。
