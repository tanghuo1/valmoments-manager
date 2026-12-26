# 轻量化方案（2026-12-18，基于 v0.15 实测）

Windows 云机安装 v0.15 后实测：共 791.4 MB，3243 个文件（size-report workflow run 50202436763）。

| 占用 | 体积 | 用途 | 处理 |
|---|---|---|---|
| QtWebEngine（Qt6WebEngineCore.dll 194.8 + resources 101.4 + 网页语言包约 40） | 约 340 MB | 只给蓝奏云登录小窗用 | 去掉；蓝奏登录改为粘贴 Cookie 或整块移除 |
| ffmpeg（BtbN gpl-shared 全功能，avcodec 117 / avfilter 36 / avformat 22） | 187.8 MB | 压缩、以后剪辑 | CI 自编精简版（h264/hevc/aac 解码，x264+nvenc/qsv/amf 编码，mp4，剪辑常用滤镜 scale/fps/overlay/xfade/drawtext 等），预计 15–30 MB，编译结果缓存 |
| 没用到的 Qt 模块（QML/Quick/3D/Pdf/Charts/Graphs/Location/虚拟键盘 等）、opengl32sw.dll 19.7、QtOpenGL.pyd 8.3 | 约 90 MB | 无 | PyInstaller 排除 |
| Qt 非中文翻译 | 约 13 MB | 无 | 只留 zh_CN |
| Qt 自带 ffmpeg（avcodec 13.5 等） | 约 20 MB | 播放器解码 | 保留 |
| PySide6 核心 + Python | 约 60–80 MB | 必需 | 保留 |

实际（v0.16）：程序目录 102.9 MB，安装包 31.8 MB。ffmpeg 暂时整个去掉，等做剪辑时再加精简版或按需下载。

以后的大功能（超分模型、抖音复刻等）做成「按需组件」：首次使用时下载到 %LOCALAPPDATA%\ValMomentsManager\components，不进安装包。下载源需考虑国内访问 GitHub 慢的问题。
