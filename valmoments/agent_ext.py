# -*- coding: utf-8 -*-
"""维护助手的 pi 扩展源码（TypeScript，由 pi 用 jiti 直接加载）。启动时写到 agent\\home\\extensions。"""

EXT_TS = r'''// 精彩瞬间管理器 · 维护助手扩展（pi extension）
// 给 pi 增加操作本软件的专用工具；工具通过本机桥接口（127.0.0.1，随机端口 + 口令）让软件去执行。
// 有改动的操作（清缓存、改设置、运行命令、写文件）先在软件面板里弹确认，用户点「允许」才执行。
import type { ExtensionAPI } from "@earendil-works/pi-coding-agent";
import { Type } from "typebox";
import * as nodePath from "node:path";

const BRIDGE = process.env.VM_BRIDGE || "";
const TOKEN = process.env.VM_BRIDGE_TOKEN || "";
// 权限：ask=所有改动都先问；managed=视频/回放/软件自己的文件随便改，其他位置和命令先问；full=都不问（系统目录除外）
let PERM = process.env.VM_PERM || "managed";   // 每次工具调用前向软件刷新（聊天框下的「不用问我」即时生效）
const WIN = process.platform === "win32";
const SEP = WIN ? "\\" : "/";
function norm(p: unknown): string {
  let r = nodePath.resolve(process.cwd(), String(p || "").replace(/^~(?=$|[\\/])/, process.env.USERPROFILE || process.env.HOME || "~"));
  if (WIN) r = r.replace(/\//g, "\\").toLowerCase();
  return r.length > 3 ? r.replace(/[\\/]+$/, "") : r;
}
function rootsFrom(env: string | undefined): string[] {
  try { return (JSON.parse(env || "[]") as string[]).filter(Boolean).map(norm); } catch { return []; }
}
const MANAGED = rootsFrom(process.env.VM_MANAGED);
const PROTECTED = [process.env.SystemRoot, process.env.ProgramFiles, process.env["ProgramFiles(x86)"], process.env.ProgramData,
  WIN ? "c:\\$recycle.bin" : "", WIN ? "" : "/etc", WIN ? "" : "/usr", WIN ? "" : "/bin"].filter(Boolean).map(norm);
function under(p: string, roots: string[]) {
  return roots.some((r) => p === r || p.startsWith(r.endsWith(SEP) ? r : r + SEP));
}
// 返回 true = 要先问用户
function needAsk(paths: unknown[], bulk = false): boolean {
  if (PERM === "ask") return true;
  const ps = paths.filter((x) => x !== undefined && x !== null && String(x) !== "").map(norm);
  if (ps.some((p) => under(p, PROTECTED) || /^[a-z]:\\?$/i.test(p) || p === "/")) return true;   // 系统目录、整个盘
  if (PERM === "full") return false;
  if (ps.some((p) => !under(p, MANAGED))) return true;
  if (ps.some((p) => MANAGED.includes(p))) return true;    // 动整个视频目录本身
  return bulk;
}
const DANGER = /\b(format|diskpart|bcdedit|shutdown|reg\s+delete|cipher\s+\/w|vssadmin|Clear-Disk|Remove-Partition)\b/i;
const FILE_LABEL: Record<string, string> = { delete: "删除文件", move: "移动文件", copy: "复制文件", rename: "改名", mkdir: "新建文件夹" };

async function call(action: string, params: Record<string, unknown> = {}, signal?: AbortSignal) {
  if (!BRIDGE) throw new Error("没有连上软件（VM_BRIDGE 未设置）");
  const r = await fetch(BRIDGE + "/call", {
    method: "POST",
    headers: { "Content-Type": "application/json", "X-VM-Agent": TOKEN },
    body: JSON.stringify({ action, params }),
    signal,
  });
  const text = await r.text();
  let data: any;
  try { data = JSON.parse(text); } catch { data = { ok: false, error: text.slice(0, 400) }; }
  if (!r.ok || data.ok === false) throw new Error(data.error || ("HTTP " + r.status));
  return data.result;
}

function out(result: unknown) {
  const text = typeof result === "string" ? result : JSON.stringify(result, null, 1);
  return { content: [{ type: "text" as const, text: text.length > 24000 ? text.slice(0, 24000) + "\n…（已截断）" : text }], details: {} };
}

// 需要确认的动作（只读的不问）
const RISKY: Record<string, string[]> = {
  vm_maintain: ["clear_thumbs", "clear_stretch_cache", "clear_upload_tmp", "reset_window"],
  vm_transfer: ["remove", "clear_done", "restart_server", "restart_tunnel", "toggle"],
  vm_config: ["set"],
};
const LABEL: Record<string, string> = {
  clear_thumbs: "清空封面缓存（会重新生成）", clear_stretch_cache: "清空拉伸版缓存", clear_upload_tmp: "清空手机上传的临时分片",
  reset_window: "重置窗口位置和大小", remove: "从「发到手机」队列移除一项", clear_done: "清除已完成的发送记录",
  restart_server: "重启手机互传服务", restart_tunnel: "重启外网隧道", toggle: "开关手机互传", set: "修改设置",
};

export default function (pi: ExtensionAPI) {
  pi.on("tool_call", async (event: any, ctx: any) => {
    const name: string = event.toolName;
    const input: any = event.input || {};
    try { const v = await call("perm"); if (v === "ask" || v === "managed" || v === "full") PERM = v; } catch { /* 用启动时的 */ }
    let title = "";
    let detail = "";
    if (name === "powershell" || name === "bash") {
      const cmd = String(input.command || "");
      if (PERM === "full" && !DANGER.test(cmd)) return;
      title = "运行命令";
      detail = cmd.slice(0, 1500);
    } else if (name === "write") {
      if (!needAsk([input.path])) return;
      title = "写入文件";
      detail = String(input.path || "") + "\n（" + String(input.content || "").length + " 个字符）";
    } else if (name === "edit") {
      if (!needAsk([input.path])) return;
      title = "修改文件";
      detail = String(input.path || "");
    } else if (name === "vm_files" && FILE_LABEL[String(input.action)]) {
      const act = String(input.action);
      let paths: unknown[] = Array.isArray(input.paths) ? input.paths : (input.paths ? [input.paths] : []);
      if (input.path) paths = paths.concat([input.path]);
      const all = input.dest ? paths.concat([input.dest]) : paths;
      const bulk = act === "delete" && (paths.length > 30 || input.permanent === true);
      if (!needAsk(all, bulk) && !(act === "delete" && input.permanent === true && PERM !== "full")) return;
      title = FILE_LABEL[act] + (act === "delete" ? (input.permanent ? "（永久删除，不进回收站）" : "（放进回收站）") : "") +
        (paths.length > 1 ? " · " + paths.length + " 项" : "");
      const list = paths.slice(0, 12).map(String).join("\n") + (paths.length > 12 ? "\n…还有 " + (paths.length - 12) + " 项" : "");
      detail = list + (input.dest ? "\n→ " + String(input.dest) : "") + (input.new_name ? "\n→ " + String(input.new_name) : "");
    } else if (RISKY[name] && RISKY[name].includes(String(input.action))) {
      if (PERM !== "ask") return;
      title = LABEL[String(input.action)] || String(input.action);
      const rest = { ...input };
      delete rest.action;
      detail = Object.keys(rest).length ? JSON.stringify(rest) : "";
    } else {
      return;
    }
    if (!ctx.hasUI) return { block: true, reason: "没有界面可以确认，已跳过" };
    const ok = await ctx.ui.confirm(title, detail);
    if (!ok) return { block: true, reason: "用户没有允许这个操作" };
  });

  pi.registerTool({
    name: "vm_status",
    label: "软件体检",
    description: "读取精彩瞬间管理器的整体状态：版本、视频数量和目录、扫描情况、手机互传服务、外网隧道、IPv6 直连、ffmpeg 与硬件编码器、缓存占用、磁盘空间、今天日志里的错误数。排查任何问题先调用它。",
    promptSnippet: "vm_status：查看软件、互传、隧道、ffmpeg、缓存、磁盘的整体状态",
    parameters: Type.Object({}),
    async execute(_id: string, _p: any, signal: AbortSignal) { return out(await call("status", {}, signal)); },
  });

  pi.registerTool({
    name: "vm_clips",
    label: "查视频",
    description: "按关键词（英雄、地图、文件名）、类型（5/4/3=几杀，kill=击杀集锦，death=死亡集锦，other=其他）筛选视频库，返回 id、标题、时长、大小、路径、日期。",
    parameters: Type.Object({
      query: Type.Optional(Type.String({ description: "关键词，可空" })),
      kind: Type.Optional(Type.String({ description: "5 / 4 / 3 / kill / death / other / fav，可空" })),
      limit: Type.Optional(Type.Number({ description: "最多返回几条，默认 30" })),
    }),
    async execute(_id: string, p: any, signal: AbortSignal) { return out(await call("clips", p, signal)); },
  });

  pi.registerTool({
    name: "vm_logs",
    label: "看日志",
    description: "读取软件日志最后若干行（今天的，必要时 days 往前看几天）。可按关键词或级别（ERROR / WARNING）过滤。手机下载相关的日志关键词是「发到手机」，转码是「拉伸转码」，隧道是「隧道」。",
    parameters: Type.Object({
      lines: Type.Optional(Type.Number({ description: "行数，默认 120，最多 600" })),
      keyword: Type.Optional(Type.String()),
      level: Type.Optional(Type.String({ description: "ERROR 或 WARNING，可空" })),
      days: Type.Optional(Type.Number({ description: "往前看几天，默认 1（只看今天）" })),
    }),
    async execute(_id: string, p: any, signal: AbortSignal) { return out(await call("logs", p, signal)); },
  });

  pi.registerTool({
    name: "vm_transfer",
    label: "手机互传",
    description: "手机互传：status=服务/隧道/直连/最近传输速度；queue=发到手机的队列；send=把视频发到手机（clip_id，variant=orig 原视频 或 stretch 拉伸版）；remove=移除队列项（qid）；clear_done=清除已完成；restart_server=重启互传服务；restart_tunnel=重启外网隧道；toggle=开关互传（on=true/false）；speedtest=电脑本机读盘和本地回环速度测试。",
    parameters: Type.Object({
      action: Type.String({ description: "status / queue / send / remove / clear_done / restart_server / restart_tunnel / toggle / speedtest" }),
      clip_id: Type.Optional(Type.String()),
      variant: Type.Optional(Type.String()),
      qid: Type.Optional(Type.String()),
      on: Type.Optional(Type.Boolean()),
    }),
    async execute(_id: string, p: any, signal: AbortSignal) { return out(await call("transfer", p, signal)); },
  });

  pi.registerTool({
    name: "vm_stretch",
    label: "拉伸版",
    description: "拉伸版（4:3 拉满 16:9）：status=某个视频的拉伸版状态（clip_id）；prepare=开始生成（clip_id）；test=用一个短视频试跑转码，检查 ffmpeg 和编码器是否正常（可给 clip_id，不给就挑最短的）。",
    parameters: Type.Object({
      action: Type.String({ description: "status / prepare / test" }),
      clip_id: Type.Optional(Type.String()),
    }),
    async execute(_id: string, p: any, signal: AbortSignal) { return out(await call("stretch", p, signal)); },
  });

  pi.registerTool({
    name: "vm_maintain",
    label: "日常维护",
    description: "日常维护：rescan=重新扫描视频库；disk_usage=各缓存和视频目录占用；clear_thumbs=清空封面缓存；clear_stretch_cache=清空拉伸版缓存；clear_upload_tmp=清空上传临时分片；reset_window=重置窗口位置大小；open_folder=在资源管理器里打开文件夹（target=logs / config / cache / videos / recv）。",
    parameters: Type.Object({
      action: Type.String(),
      target: Type.Optional(Type.String()),
    }),
    async execute(_id: string, p: any, signal: AbortSignal) { return out(await call("maintain", p, signal)); },
  });

  pi.registerTool({
    name: "vm_files",
    label: "文件管理",
    description: "管理电脑上的文件（视频、对局回放、软件自己的文件，也可以是任何文件夹）。" +
      "list=列文件夹（path，recursive，pattern 如 *.mp4，sort=time/size/name，limit）；" +
      "search=递归找文件（path 为起点，name 关键词，pattern，min_mb，older_than_days，newer_than_days）；" +
      "info=文件/文件夹大小和时间（paths）；duplicates=找重复视频（paths 可空=所有视频目录，按大小+内容指纹）；" +
      "delete=删除（paths；默认放进回收站可还原，permanent=true 才永久删）；move/copy=移动/复制到 dest 文件夹（paths，overwrite）；" +
      "rename=改名（path，new_name 只给新文件名）；mkdir=新建文件夹（path）；reveal=在资源管理器里显示（path）。" +
      "改动视频/回放目录后软件会自动重新扫描。路径一律用绝对路径。",
    promptSnippet: "vm_files：列出、搜索、查重、删除（回收站）、移动、复制、改名电脑上的文件",
    parameters: Type.Object({
      action: Type.String({ description: "list / search / info / duplicates / delete / move / copy / rename / mkdir / reveal" }),
      path: Type.Optional(Type.String()),
      paths: Type.Optional(Type.Array(Type.String())),
      dest: Type.Optional(Type.String()),
      new_name: Type.Optional(Type.String()),
      pattern: Type.Optional(Type.String()),
      name: Type.Optional(Type.String()),
      recursive: Type.Optional(Type.Boolean()),
      sort: Type.Optional(Type.String()),
      limit: Type.Optional(Type.Number()),
      min_mb: Type.Optional(Type.Number()),
      older_than_days: Type.Optional(Type.Number()),
      newer_than_days: Type.Optional(Type.Number()),
      permanent: Type.Optional(Type.Boolean()),
      overwrite: Type.Optional(Type.Boolean()),
    }),
    async execute(_id: string, p: any, signal: AbortSignal) { return out(await call("files", p, signal)); },
  });

  pi.registerTool({
    name: "vm_config",
    label: "设置",
    description: "读取或修改软件设置。get 返回可改的设置项和当前值；set 修改一项（key、value）。只能改 get 列出来的项。",
    parameters: Type.Object({
      action: Type.String({ description: "get / set" }),
      key: Type.Optional(Type.String()),
      value: Type.Optional(Type.Any()),
    }),
    async execute(_id: string, p: any, signal: AbortSignal) { return out(await call("config", p, signal)); },
  });
}
'''
