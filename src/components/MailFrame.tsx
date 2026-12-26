// 邮件正文的显示：放进不允许运行脚本的沙箱 iframe，自动撑到内容高度。
// 远程图片默认不加载（防跟踪），点一下才放行。

import { openUrl } from "@tauri-apps/plugin-opener";
import { useEffect, useMemo, useRef } from "react";

import { useUi } from "../lib/store";
import type { Addr } from "../lib/types";

const CID_BASE = "http://mailhub.localhost/cid";
const REMOTE_IMG = /<img[^>]+src=["'](?:https?:)?\/\//i;

const STYLE = `
html { font: 14px/1.7 "Segoe UI", "Microsoft YaHei UI", "Microsoft YaHei", system-ui, sans-serif; color: #1b1d21; background: #fbfcfd; -webkit-text-size-adjust: 100%; overflow: hidden; }
/* 正文统一留内边距：裸 HTML（一行一个 <p> 没有自带样式）会贴到卡片边缘，
   纯文本同样受益。!important 防止邮件自带样式把 padding 抹成 0 */
body { margin: 0; padding: 12px 16px !important; overflow-wrap: anywhere; word-break: break-word; user-select: text; cursor: auto; }
img { max-width: 100%; height: auto; }
.no-remote img[src^="http:"], .no-remote img[src^="https:"], .no-remote img[src^="//"] { display: none !important; }
a { color: #2b62d9; text-decoration: none; }
a:hover { text-decoration: underline; }
blockquote { margin: 8px 0; padding: 4px 14px; border-left: 3px solid #d9dce1; color: #5b616b; }
pre, code, kbd { font-family: "Cascadia Mono", Consolas, monospace; font-size: 13px; }
pre { white-space: pre-wrap; }
table { max-width: 100%; }
hr { border: 0; border-top: 1px solid #e2e4e8; margin: 16px 0; }
/* 内边距由 body 统一提供，这里只管纯文本特有的换行和行距 */
.plain { margin: 0; white-space: pre-wrap; font-family: inherit; line-height: 1.6; }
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
  const wrapRef = useRef<HTMLDivElement>(null);
  const doc = useMemo(() => buildDoc(html, remote), [html, remote]);
  const openCompose = useUi((s) => s.openCompose);

  useEffect(() => {
    const frame = ref.current;
    if (!frame) return;
    let inner: ResizeObserver | undefined;
    let outer: ResizeObserver | undefined;
    // 内容比容器宽（营销邮件的定宽容器）：整个 iframe 等比缩小到正好放下，
    // 相当于 PDF 的适宽缩放，排版完整不裁字。scale 压在 iframe 元素上，
    // 布局高度不变，所以外层 div 的高度要乘上 scale。尺寸直接写样式不走
    // React 状态：state 回环（布局 → 观察器 → setState → 布局）正是之前
    // 画布自己往下长的根源，直接写是幂等的，天然收敛
    const fit = () => {
      const wrap = wrapRef.current;
      const d = frame.contentDocument;
      const root = d?.documentElement;
      if (!wrap || !d || !root) return;
      const w = wrap.clientWidth;
      if (!w) return;
      // 量之前先把视口压回基础尺寸：scrollWidth/Height 取"内容和视口的较大者"，
      // 缩放态留下的大视口会让缩小后的内容永远量不出来，画布退不回 1:1。
      // 中间的过渡值和最终值在同一个任务里写完，浏览器不会把中间态画出来
      frame.style.width = `${w}px`;
      frame.style.height = "40px";
      const contentW = Math.max(root.scrollWidth, d.body?.scrollWidth ?? 0);
      const scale = contentW > w + 1 ? Math.max(0.3, w / contentW) : 1;
      // 高度要按最终宽度量：缩放态视口更宽，重排之后高度会变
      frame.style.width = scale < 1 ? `${Math.ceil(contentW)}px` : "";
      const fullH = Math.ceil(root.scrollHeight);
      frame.style.height = `${fullH}px`;
      frame.style.transform = scale < 1 ? `scale(${scale})` : "";
      if (wrapRef.current) wrapRef.current.style.height = `${Math.ceil(fullH * scale)}px`;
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
    // 每次换正文 iframe 都会重新加载文档，监听要跟着重挂
    const onLoad = () => {
      const d = frame.contentDocument;
      if (!d) return;
      inner?.disconnect();
      outer?.disconnect();
      fit();
      inner = new ResizeObserver(fit);
      if (d.documentElement) inner.observe(d.documentElement);
      // 容器宽度变了（拖分隔条、改窗口大小）也要重算缩放
      outer = new ResizeObserver(fit);
      if (wrapRef.current) outer.observe(wrapRef.current);
      d.querySelectorAll("img").forEach((img) => img.addEventListener("load", fit));
      d.addEventListener("click", onClick);
    };
    frame.addEventListener("load", onLoad);
    return () => {
      frame.removeEventListener("load", onLoad);
      inner?.disconnect();
      outer?.disconnect();
      frame.contentDocument?.removeEventListener("click", onClick);
    };
  }, [doc, openCompose]);

  return (
    <div ref={wrapRef} className="overflow-hidden" style={{ height: 80 }}>
      <iframe
        ref={ref}
        title="邮件正文"
        sandbox="allow-same-origin"
        srcDoc={doc}
        style={{ height: 80, transformOrigin: "0 0" }}
        className="block w-full border-0"
      />
    </div>
  );
}

function parseMailto(href: string): Addr[] {
  const body = href.slice(7);
  const addr = body.split("?")[0].trim();
  return addr ? [{ name: "", email: decodeURIComponent(addr) }] : [];
}
