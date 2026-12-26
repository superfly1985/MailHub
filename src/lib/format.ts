// 日期、大小、头像颜色这类小工具。

import type { FolderRole } from "./types";

const pad = (n: number) => String(n).padStart(2, "0");

/** 列表里的时间：今天只显示时刻，今年显示月日，更早显示年月日 */
export function fmtDate(sec: number | null | undefined): string {
  if (!sec) return "";
  const d = new Date(sec * 1000);
  const now = new Date();
  const sameDay = (a: Date, b: Date) =>
    a.getFullYear() === b.getFullYear() && a.getMonth() === b.getMonth() && a.getDate() === b.getDate();
  if (sameDay(d, now)) return `${pad(d.getHours())}:${pad(d.getMinutes())}`;
  if (d.getFullYear() === now.getFullYear()) return `${d.getMonth() + 1}月${d.getDate()}日`;
  return `${d.getFullYear()}/${d.getMonth() + 1}/${d.getDate()}`;
}

/** 详情里的完整时间 */
export function fmtFullDate(sec: number | null | undefined): string {
  if (!sec) return "";
  const d = new Date(sec * 1000);
  const week = "日一二三四五六"[d.getDay()];
  return `${d.getFullYear()}年${d.getMonth() + 1}月${d.getDate()}日 周${week} ${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

/** "3 分钟前" */
export function fmtRelative(sec: number | null | undefined): string {
  if (!sec) return "从未";
  const diff = Math.max(0, Date.now() / 1000 - sec);
  if (diff < 60) return "刚刚";
  if (diff < 3600) return `${Math.floor(diff / 60)} 分钟前`;
  if (diff < 86400) return `${Math.floor(diff / 3600)} 小时前`;
  return `${Math.floor(diff / 86400)} 天前`;
}

export function fmtDuration(ms: number): string {
  return ms < 1000 ? `${ms} ms` : `${(ms / 1000).toFixed(1)} 秒`;
}

export function fmtSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(bytes < 10240 ? 1 : 0)} KB`;
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / 1024 / 1024).toFixed(1)} MB`;
  return `${(bytes / 1024 / 1024 / 1024).toFixed(2)} GB`;
}

/** 头像上的字：中文名取最后一个字，英文名取首字母 */
export function initialOf(name: string, email: string): string {
  const base = (name || email).trim();
  if (!base) return "?";
  const last = [...base].pop() ?? "?";
  return /[a-z]/i.test(last) ? last.toUpperCase() : last;
}

const AVATAR_COLORS = [
  "#2b62d9",
  "#0e8a6d",
  "#b4530a",
  "#7c3aed",
  "#0e7490",
  "#be185d",
  "#4d7c0f",
  "#b91c1c",
];

/** 同一个发件人永远是同一个颜色 */
export function colorOf(key: string): string {
  let h = 0;
  for (const ch of key) h = (h * 31 + ch.codePointAt(0)!) >>> 0;
  return AVATAR_COLORS[h % AVATAR_COLORS.length];
}

export function addrText(name: string, email: string): string {
  return name && !name.includes("@") ? name : email;
}

export function isImage(name: string): boolean {
  return /\.(png|jpe?g|gif|webp|bmp|svg|avif)$/i.test(name);
}

export function textToHtml(text: string): string {
  const escape = (s: string) =>
    s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");
  return text
    .split(/\r?\n\r?\n/)
    .map((p) => `<p>${escape(p).replace(/\r?\n/g, "<br />") || "<br />"}</p>`)
    .join("");
}

export function htmlToText(html: string): string {
  const doc = new DOMParser().parseFromString(html, "text/html");
  doc.querySelectorAll("br").forEach((br) => br.replaceWith("\n"));
  // 块级元素之间补换行，免得段落粘在一起
  doc.querySelectorAll("p, div, li, tr, h1, h2, h3, blockquote, pre").forEach((el) => {
    el.append("\n");
  });
  return (doc.body.textContent ?? "").replace(/\n{3,}/g, "\n\n").trim();
}

/** 各家服务器报的文件夹名有中有英（INBOX / Junk / Sent Messages…），系统文件夹按角色统一成中文；自定义文件夹保留原名 */
export function folderDisplayName(f: { role: FolderRole; display_name: string }): string {
  const byRole: Partial<Record<FolderRole, string>> = {
    inbox: "收件箱",
    sent: "已发送",
    drafts: "草稿箱",
    trash: "已删除",
    junk: "垃圾邮件",
    archive: "归档",
  };
  return byRole[f.role] ?? f.display_name;
}
