# 扩展接口说明（VM-37～44 预留）

基础版只定义类型与边界，不提供实现，界面不显示假入口（计划 04 §2）。

## 已在代码中的边界

| 边界 | 位置 | 说明 |
| --- | --- | --- |
| `EffectSpec { kind, plugin, params, enabled, ..extra }` | `crates/core/src/ext.rs` | 挂在 `Segment.effects`。工程读写原样保留未知效果；`RenderPlan::compile` 遇到内置渲染器不认识的效果返回 `UnsupportedEffect`，界面据此提示「需要插件 / 另存无效果副本」。`BUILTIN_EFFECTS` 目前为空。 |
| `EventCandidate { clip_id, source_pts(字符串), category, confidence, evidence, model_version, origin }` | `crates/core/src/ext.rs`，表 `events` | AI 识别、人工标记与旧版锚点共用。模板只读「已确认锚点」（`annotations.anchor_ms`），候选不自动改人工标记。 |
| `ExternalProjectExporter` trait | `crates/core/src/ext.rs` | 从已解析 `ProjectV1` 单向导出（如 Shotcut MLT），返回 `unmapped` 列表。 |
| `MatchSource` 约定 | `crates/library/src/aclos.rs` + `matchsync.rs` | 来源只需产出 `SourceRecord`（稳定 `record_id` + `revision`、账号、对局、明确文件路径）和游标，交给 `matchsync::ingest` 在一个事务里合并。新增来源（如 WeGame 历史、外部回放索引）照此接入。 |
| 任务处理器 | `crates/jobs`：`Handler` trait + `Queue::register(kind, lane, handler)` | 超分、AI 识别等耗时任务注册为新 kind，自动获得排队、取消、重试、重启后中断标记、进度节流。 |
| 媒体工具 | `crates/media/src/tools.rs` | 按需下载的扩展可执行文件放在数据目录 `bin/`，同样用 `MediaTools` 风格的定位与无窗口运行。 |
| 渲染计划 | `crates/core/src/plan.rs` + `crates/media/src/compile.rs` | 新效果在 `PlanCompiler` 里追加滤镜链；测试走同一编译器（`vmtest` Media 组）。 |

## 后续阶段建议

1. **VM-37 扩展管理**：扩展包 = 清单（id、版本、来源、哈希/签名、平台、所需空间）+ 文件；下载到数据目录临时位置 → 校验 → 原子安装；卸载只删扩展目录；运行在 Rust 侧子进程（沿用 jobs 取消协议）。
2. **VM-38 原生播放 Spike**：若真机 PLAY-01 不达标，按 04 §1 在 Windows 上试 `MediaPlayer` + 交换链与 WebView2 合成；保持 `open_clip` / 帧定位命令不变，前端只换预览组件。
3. **VM-39/40 AI 识别**：先建人工标注集（`events.origin='manual'`），模型输出写 `events`（`origin='model'`、`model_version`），界面提供确认按钮把候选转为锚点。
4. **VM-41/42 调色与超分**：作为 `EffectSpec` + 扩展；预览用低清代理，导出走 `PlanCompiler`，CPU/GPU 不可用时明确禁用。
5. **VM-43 Shotcut 导出**：实现 `ExternalProjectExporter`，`unmapped` 在导出前展示。
6. **VM-44 手机传输**：基础版已暂停；恢复时在 Rust 侧单独 crate 实现 v0.18 协议（端口、令牌、配对码），不进首屏路径。
