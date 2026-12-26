// 邮件正文的显示：放进不允许运行脚本的沙箱 iframe，自动撑到内容高度。
// 远程图片默认不加载（防跟踪），点一下才放行。

import { openUrl } from "@tauri-apps/plugin-opener";
import { useEffect, useMemo, useRef, useState } from "react";

import { loadPref, savePref } from "../lib/prefs";
import { useUi } from "../lib/store";
import type { Addr } from "../lib/types";

const CID_BASE = "http://mailhub.localhost/cid";
const REMOTE_IMG = /<img[^>]+src=["'](?:https?:)?\/\//i;

const STYLE = `
html { font: 14px/1.7 "Segoe UI", "Microsoft YaHei UI", "Microsoft YaHei", system-ui, sans-serif; color: #1b1d21; background: #fff; -webkit-text-size-adjust: 100%; overflow: hidden; }
body { margin: 0; padding: 0; overflow-wrap: anywhere; word-break: break-word; user-select: text; cursor: auto; }
img { max-width: 100%; height: auto; }
.no-remote img[src^="http:"], .no-remote img[src^="https:"], .no-remote img[src^="//"] { display: none !important; }
a { color: #2b62d9; text-decoration: none; }
a:hover { text-decoration: underline; }
blockquote { margin: 8px 0; padding: 4px 14px; border-left: 3px solid #d9dce1; color: #5b616b; }
pre, code, kbd { font-family: "Cascadia Mono", Consolas, monospace; font-size: 13px; }
pre { white-space: pre-wrap; }
table { max-width: 100%; }
hr { border: 0; border-top: 1px solid #e2e4e8; margin: 16px 0; }
.plain { margin: 0; white-space: pre-wrap; font-family: inherit; }
`;

function buildDoc(body: string, remote: boolean) {
  const img = remote ? `img-src data: ${CID_BASE}/ https: http:;` : `img-src data: ${CID_BASE}/;`;
  return `<!doctype html><html class="${remote ? "" : "no-remote"}"><head><meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; ${img} style-src 'unsafe-inline'; font-src data:">
<style>${STYLE}</style></head><body>${body}</body></html>`;
}

export function hasRemoteImages(html: string): boolean {
  return REMOTE_IMG.test(html);
}

export function bodyHtml(d: { body_html: string; body_text: string }): string {
  if (d.body_html.trim()) return d.body_html;
  const escape = (s: string) => s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
  return `<pre class="plain">${escape(d.body_text)}</pre>`;
}

const escapeHtml = (s: string) => s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");

export function bodyTextOf(d: { body_html: string; body_text: string }): string {
  if (d.body_text.trim()) return d.body_text;
  const doc = new DOMParser().parseFromString(d.body_html, "text/html");
  return doc.body.textContent ?? "";
}

/** 回复时引用的原文 */
export function quoteHtml(d: { from_name: string; from_email: string; date: number | null; body_html: string; body_text: string }): string {
  const who = escapeHtml(d.from_name || d.from_email);
  return `<p></p><p>在 ${fmtDateCn(d.date)}，${who} 写道：</p><blockquote>${bodyHtml(d)}</blockquote>`;
}

/** 转发时顶上那段邮件头 */
export function forwardHeader(d: {
  from_name: string;
  from_email: string;
  date: number | null;
  subject: string;
  to: Addr[];
  cc: Addr[];
}): string {
  const line = (k: string, v: string) => `<div>${k}：${escapeHtml(v)}</div>`;
  const names = (list: Addr[]) => list.map((a) => a.name || a.email).join("、");
  return [
    `<div style="border-left: 3px solid #d9dce1; padding-left: 14px; color: #5b616b; font-size: 13px; line-height: 1.8">`,
    line("发件人", d.from_name ? `${d.from_name} &lt;${escapeHtml(d.from_email)}&gt;` : d.from_email),
    line("发送时间", fmtDateCn(d.date)),
    line("收件人", names(d.to)),
    ...(d.cc.length ? [line("抄送", names(d.cc))] : []),
    line("主题", d.subject || "(无主题)"),
    `</div>`,
    `<p></p>`,
  ].join("");
}

function fmtDateCn(sec: number | null): string {
  if (!sec) return "";
  const d = new Date(sec * 1000);
  const p = (n: number) => String(n).padStart(2, "0");
  return `${d.getFullYear()}年${d.getMonth() + 1}月${d.getDate()}日 ${p(d.getHours())}:${p(d.getMinutes())}`;
}

export function MailFrame({ html, remote }: { html: string; remote: boolean }) {
  const ref = useRef<HTMLIFrameElement>(null);
  const [height, setHeight] = useState(80);
  const doc = useMemo(() => buildDoc(html, remote), [html, remote]);
  const openCompose = useUi((s) => s.openCompose);
  // Ctrl+滚轮调的正文倍率，记住上次的值；所有窗口共用
  const [zoom, setZoom] = useState(() => loadPref("body-zoom", 1));
  const zoomRef = useRef(zoom);
  zoomRef.current = zoom;

  useEffect(() => {
    const frame = ref.current;
    if (!frame) return;
    let observer: ResizeObserver | undefined;
    const fit = () => {
      const root = frame.contentDocument?.documentElement;
      if (root) setHeight(Math.ceil(root.scrollHeight) + 4);
    };
    // 正文里的链接交给系统浏览器打开；mailto 直接写信
    const onClick = (e: MouseEvent) => {
      const a = (e.target as HTMLElement | null)?.closest("a[href]") as HTMLAnchorElement | null;
      if (!a) return;
      e.preventDefault();
      const href = a.getAttribute("href") ?? "";
      if (href.toLowerCase().startsWith("mailto:")) {
        openCompose({ to: parseMailto(href) });
      } else if (/^https?:\/\//i.test(href)) {
        void openUrl(href);
      }
    };
    // Ctrl+滚轮调正文大小；滚轮在 iframe 里，父页面收不到，得挂在 iframe 文档上
    const onWheel = (e: WheelEvent) => {
      if (!e.ctrlKey && !e.metaKey) return;
      e.preventDefault();
      const next = Math.min(2.4, Math.max(0.6, zoomRef.current * (e.deltaY < 0 ? 1.1 : 1 / 1.1)));
      const rounded = Math.round(next * 100) / 100;
      setZoom(rounded);
      savePref("body-zoom", rounded);
    };
    // 倍率直接改 iframe 的根字号，不用重建文档（重建会闪一下）
    const applyZoom = () => {
      const root = frame.contentDocument?.documentElement;
      if (root) root.style.fontSize = `${Math.round(14 * zoomRef.current * 10) / 10}px`;
    };
    // 每次换正文 iframe 都会重新加载文档，监听要跟着重挂
    const onLoad = () => {
      const d = frame.contentDocument;
      if (!d) return;
      observer?.disconnect();
      fit();
      observer = new ResizeObserver(fit);
      if (d.documentElement) observer.observe(d.documentElement);
      d.querySelectorAll("img").forEach((img) => img.addEventListener("load", fit));
      d.addEventListener("click", onClick);
      d.addEventListener("wheel", onWheel, { passive: false });
      applyZoom();
    };
    frame.addEventListener("load", onLoad);
    return () => {
      frame.removeEventListener("load", onLoad);
      observer?.disconnect();
      frame.contentDocument?.removeEventListener("click", onClick);
      frame.contentDocument?.removeEventListener("wheel", onWheel);
    };
  }, [doc, openCompose]);

  // 倍率变了直接改根字号
  useEffect(() => {
    const root = ref.current?.contentDocument?.documentElement;
    if (root) root.style.fontSize = `${Math.round(14 * zoom * 10) / 10}px`;
  }, [zoom, doc]);

  return (
    <iframe
      ref={ref}
      title="邮件正文"
      sandbox="allow-same-origin"
      srcDoc={doc}
      style={{ height, minHeight: 80 }}
      className="block w-full border-0"
    />
  );
}

function parseMailto(href: string): Addr[] {
  const body = href.slice(7);
  const addr = body.split("?")[0].trim();
  return addr ? [{ name: "", email: decodeURIComponent(addr) }] : [];
}
