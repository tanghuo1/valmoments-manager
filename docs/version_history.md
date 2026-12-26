
## v0.16（2026-12-18，commit 9c90790f）轻量化
- 按用户要求移除全部网盘/蓝奏云上传功能（share.py、upload_ui.py、上传按钮、多选条、右键下载链接、上传任务页、设置卡）；启动时清掉旧 cfg 里的 lanzou_* / share_links 和 %LOCALAPPDATA%\ValMomentsManager\share_tmp、web。
- 去掉 QtWebEngine、ffmpeg（只有上传在用）、requests。CI 增加 Slim 步骤删无用 Qt 模块/QML/翻译/opengl32sw；自检加 MP4 解码后端、SVG、播放器错误检查。
- 结果：程序目录 147.9→102.9 MB（v0.15 安装后 791 MB），安装包 218 MB→31.8 MB。

## v0.17（2026-12-18，commit afd2d200）
- 播放器新增「拉伸」开关（快捷键 A，记忆在 cfg['stretch']）：VideoBox 容器按显示器比例摆放画面并 IgnoreAspectRatio，4:3 录像显示成游戏里的拉伸效果；全屏同样生效；拉伸时截图也按显示器比例拉伸。
- 分辨率以解码出的真实画面为准（videoSink 首帧），和记录不同时替换并写日志。用户录像实际为 960×720（游戏 1440×1080 4:3 拉伸）。

## v0.18（2026-12-18，commit 89ded125）手机互传·电脑端
- 新增 remote.py（纯标准库）：Hub（视频列表、发到手机队列 send_queue.json、分片上传）、Server（ThreadingHTTPServer 0.0.0.0:53418，X-VM-Token 鉴权，Range 下载）、Stretcher（拉伸成 16:9，编码器 nvenc→amf→mf，音频复制，缓存 %LOCALAPPDATA%\ValMomentsManager\stretch，3GB/7 天清理）、Tunnel（cloudflared 按需下载到 ...\bin，tunnel login→cert，create+route dns，config.yml 运行并自动重连）。
- 新增 transfer_ui.py：「手机互传」面板（开关、域名+一键设置、二维码配对 JSON {app,v,n,u[],t}、传输记录、接收文件夹、开机自启 HKCU Run --tray、关闭到托盘）。
- main.py：导航「手机互传」、右键「发到手机→原视频/拉伸版」、托盘、--tray 启动、自检加 ffmpeg/编码器/二维码/互传服务 ping。
- CI：新 ffmpeg job（.github/scripts/build_ffmpeg.sh，mingw 交叉编译，约 6MB，h264_mf/nvenc/amf，按脚本 hash 缓存）→ dist\ValMoments\ffmpeg。requirements 加 qrcode。

## v0.19（2026-12-18，commit f393c6d5）安卓 App 第一版
- ValMoments/android：Kotlin，无 AndroidX/谷歌服务，minSdk 26，target 35，ZXing 扫码（zxing-android-embedded 4.3.0 非传递 + core 3.5.3），R8 压缩，APK 约 240KB。固定签名 android/app/release.p12（PKCS12，别名 valmoments），包名 com.valmoments.app，versionCode 由 VERSION 算（0.19→19）。
- 功能：扫码/粘贴配对；先试局域网（1.2s）再外网；视频列表（封面、几杀角标、英雄·几杀·地图、日期·时长·大小·胜负）、分类筛选（含「未下载」）；每条「原视频」「拉伸版」下载（拉伸版先轮询 /api/prepare），断点续传，存相册 Movies/ValMoments；打开 App 自动领取电脑发来的队列并回报 done；「传到电脑」多选文件或从别的 App 分享进来，48MB 分片上传；前台服务+通知栏进度，失败自动重试 4 次。
- 电脑端：/app 无需 token 直接下载 APK（安装包内 android\ValMoments.apk）；配对卡加「① 安装 App」二维码。CI 新增 android job（setup-java 17 + gradle 8.11.1，AGP 8.7.3，Kotlin 2.0.21），Release 同时附 ValMoments_Phone_<版本>.apk。

## v0.20（2026-12-18，commit 76142eb0）
- 修手机点「扫码配对」闪退：zxing-android-embedded 之前设了 isTransitive=false，缺 androidx.core（ActivityCompat，扫码库申请相机权限用）。已恢复传递依赖，APK 约 308KB。
- 配对码改为 valmoments://pair?d=<base64url(JSON)>，App 注册该链接，系统相机/扫一扫可直接打开 App 配对；App 仍兼容旧 JSON。
- App 记录闪退（filesDir/crash.txt），下次打开弹窗可复制。电脑端加「复制配对信息」。

## 电脑端 v0.21 / 手机 App v1.1（2026-12-18，commit 713c0757）
- 版本号拆开：手机 App 版本写在 android/version.txt（1.1 起，versionCode=主*10000+次*100），单独发布到 tag app-v<版本>（make_latest false）；电脑端 Release v<VERSION> 只放安装包，安装包内 android\ValMoments.apk + version.txt。
- App 显式依赖 androidx.core:core:1.13.1（扫码库要 ContextCompat/ActivityCompat，自己不带；OPPO PKT110 Android 17 闪退日志确认），APK 约 354KB。
- 电脑端互传页显示 App 版本；/api/info 多 appVersion。

## 电脑端 v0.22 / App v1.2（2026-12-18，commit 774485e3）
- 电脑端：内容区宽度 < 1240 时进入窄窗口模式（播放器移到 root_stack 里单独的 player_page，单击视频进入，「← 返回列表」/Esc 返回暂停；宽窗口自动放回右侧）；全屏兼容两种位置。拉伸码率改为原码率×1.05（3–12Mbps），缓存 key 加 _v2；每次大文件下载写日志「发到手机[外网/局域网 IP]…MB/s，中断原因」。
- App：让出状态栏/导航栏（targetSdk 35 默认铺满）；所有地址并行探测（局域网 1.5 秒内优先）；视频列表缓存到 clips.json 启动先显示；下载改为 8MB 一段的 Range 请求（解决用户反馈外网下载卡 0%、「网络断了」），显示速度。
- 用户反馈（OPPO PKT110，5G 外网）：拉伸版 3:22 视频 355MB 下载卡 0%，连接慢；桌面 1320px 宽窗口播放器区域出现黑线错位。

## 电脑端 v0.23 / App v1.3（2026-12-21）
- **维护助手**（新）：agent.py（Node.js 便携版 + npm 装 pi `@earendil-works/pi-coding-agent@1.10.0`，均按需下载到 %LOCALAPPDATA%\ValMomentsManager\agent，国内先走 npmmirror；pi 以 `--mode rpc` 子进程运行；本机桥接口 127.0.0.1 随机端口+口令）；agent_ext.py（pi 扩展 TS 源码：vm_status / vm_clips / vm_logs / vm_transfer / vm_stretch / vm_maintain / vm_config 工具，tool_call 钩子对改动操作弹确认）；agent_tools.py（工具实现，UiCall 切回界面线程）；agent_ui.py（悬浮按钮与面板：Qt.Tool 无边框透明小窗，只能在主窗口范围拖动，跟随主窗口移动/最小化/全屏隐藏；面板四角圆角+阴影，右上角 × 只关面板；启用页/模型设置页/对话页，Markdown 回复、工具卡、确认卡、错误卡）。服务商预设 DeepSeek / Kimi / 智谱 / MiniMax / OpenRouter / 自定义 OpenAI 兼容；密钥 DPAPI 加密存 config。设置页加「维护助手」卡片。Windows 上用 powershell 工具代替 bash（不需要 Git Bash）。
- **提速**：拉伸版默认「快速」模式（h264_metadata/hevc_metadata 改 SAR=4/3，流复制，几秒完成、无损；可在互传页改回重新编码）；精简 ffmpeg 加 h264_metadata、hevc_metadata bsf。互传服务双栈（IPv4+IPv6）监听，/api/info 返回 direct（局域网 + 公网 IPv6 地址），App 连上后自动试 IPv6 直连，不绕 Cloudflare；cloudflared 固定 protocol: http2。日志「发到手机[线路]」约每 64MB 记一行，hub.stats 保存最近速度给助手。
- App 1.3：下载改为 4 条连接并发、4MB 一段（Range），.parts 记录已完成段断点续传；Store 缓存直连地址；状态显示 局域网 / IPv6直连 / 外网。

## 电脑端 v0.24（2026-12-21）
- 维护助手新增「Magpie（本机模型网关）」服务商：读 ~/.config/magpie/settings.json 的端口（默认 3425），GET /api/hello 确认是 magpie，GET /v1/models 列出模型（供应商/模型、group/…）填进下拉框；密钥可留空（默认 magpie，设了网关 Key 才填）；pi 里注册为 magpie 自定义供应商（openai-completions，baseUrl 本机 /v1）。

## 电脑端 v0.25（2026-12-21）
- 维护助手输入框：按排版后的真实像素算高度（中文回退字体行高比主字体大，原来按 lineSpacing×行数偏矮，第二行时第一行被顶出），放得下时滚动归零，最多 6 行后滚到光标。
- 对话内容不再被长路径撑宽截断：内容宽度锁定为可视区宽，长串（路径/网址）在 \ / . _ - 处或每 12 字符插零宽空格换行，代码块 pre-wrap；复制时自动去掉零宽空格。
- 悬浮按钮/面板拖动：按 7ms 定时读当前光标位置一步到位挪窗口（不再按每个鼠标事件挪，快速甩动不落后），按钮拖动 grabMouse；拖动中光标用 Windows 原生「移动」光标（SizeAll，替换 Qt 位图握拳手），拖出圆外不触发离开动画。
- 助手权限三档（设置里「助手权限」，cfg agent_perm，默认 managed）：谨慎=所有改动都问；标准=视频/回放/软件自己的文件（安装目录、数据目录、设置、日志、手机传来的、截图）直接改，其他位置、永久删除、一次删 >30 个、运行命令先问；完全访问=都不问，系统目录/整盘/危险命令仍问。新增 vm_files 工具（list/search/info/duplicates/delete 回收站/move/copy/rename/mkdir/reveal），改动视频目录后自动重扫；开放 pi 的 ls 工具。旧的 agent_auto_allow 废弃。

## 电脑端 v0.26（2026-12-21）
- 聊天框下加「不用问我」开关（= 完全访问，关掉回到之前的档位 agent_perm_prev），即时生效：扩展每次工具调用前向软件读当前权限（桥接口 action perm），不用重启助手。确认卡加「允许，以后都不问」（允许并打开开关）。系统目录、整盘、危险命令仍会问。
