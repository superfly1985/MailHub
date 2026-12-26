// 右侧阅读窗格：邮件头、操作按钮、正文、附件。

import { useQueryClient } from "@tanstack/react-query";
import { open, save } from "@tauri-apps/plugin-dialog";
import {
  Archive,
  ArrowLeft,
  ChevronDown,
  CircleX,
  Download,
  FolderOpen,
  Forward,
  Image,
  Mail,
  MailOpen,
  Paperclip,
  Reply,
  ReplyAll,
  Star,
  Trash,
} from "lucide-react";
import { useEffect, useRef, useState, type ReactNode } from "react";

import { Avatar } from "./Avatar";
import { MailFrame, bodyHtml, forwardHeader, hasRemoteImages, quoteHtml } from "./MailFrame";
import { Button, EmptyState, IconButton, Spinner } from "./ui";
import { api, system } from "../lib/api";
import { cn } from "../lib/cn";
import { fmtFullDate, fmtSize, isImage } from "../lib/format";
import { useFolders, useMailActions, useMessage, useSettings } from "../lib/queries";
import { toastError, useUi } from "../lib/store";
import type { Addr, Attachment, MessageDetail } from "../lib/types";

/** `back`：设置里关掉阅读窗格时，邮件占满整栏，顶上给一个返回列表的按钮 */
export function ReadingPane({ back = false }: { back?: boolean }) {
  const id = useUi((s) => s.selectedId);
  const select = useUi((s) => s.select);
  return (
    <section className="flex min-w-0 flex-1 flex-col bg-surface">
      {back && id !== null && (
        <div className="flex h-10 shrink-0 items-center border-b border-line px-2">
          <Button size="sm" variant="ghost" onClick={() => select(null)}>
            <ArrowLeft className="h-4 w-4" />
            返回列表
          </Button>
        </div>
      )}
      {id === null ? <Placeholder /> : <MessageView key={id} id={id} />}
    </section>
  );
}

function Placeholder() {
  return (
    <EmptyState
      icon={<Mail />}
      title="选择一封邮件阅读"
      hint={
        <>
          ↑ ↓ 切换邮件，Delete 删除
          <br />
          搜索框支持 from: to: subject: is:unread has:attachment after:2026-01-01
        </>
      }
    />
  );
}

function MessageView({ id }: { id: number }) {
  const { data: d, isPending, isError, error } = useMessage(id);
  const { setFlags } = useMailActions();
  const settings = useSettings();
  const openCompose = useUi((s) => s.openCompose);
  const selectedId = useUi((s) => s.selectedId);

  // 打开即标已读（可在设置里关，或延迟一下——快速翻邮件时不会全被标掉）
  const unread = d?.unread;
  const markRead = settings.data?.mark_read_on_open ?? true;
  const delay = settings.data?.mark_read_delay_ms ?? 800;
  useEffect(() => {
    if (!unread || !markRead || selectedId !== id) return;
    const t = window.setTimeout(() => {
      void setFlags([id], { unread: false });
    }, delay);
    return () => window.clearTimeout(t);
    // 只在刚打开这封邮件时计时
  }, [id, unread, markRead, delay]);

  if (isPending) {
    return (
      <div className="flex flex-1 items-center justify-center text-fg-3">
        <Spinner className="h-5 w-5" />
      </div>
    );
  }
  if (isError || !d) {
    return <EmptyState icon={<CircleX />} title="打不开这封邮件" hint={error instanceof Error ? error.message : String(error)} />;
  }

  const reply = () =>
    openCompose({
      accountId: d.account_id,
      to: d.reply_to.length ? d.reply_to : [{ name: d.from_name, email: d.from_email }],
      subject: re(d.subject),
      html: quoteHtml(d),
      inReplyTo: d.message_id,
      references: [...d.references, ...(d.message_id ? [d.message_id] : [])],
    });
  const replyAll = () => {
    const sender = d.reply_to.length ? d.reply_to : [{ name: d.from_name, email: d.from_email }];
    const self = d.account_email?.toLowerCase();
    const others = [...d.to, ...d.cc].filter((a) => a.email.toLowerCase() !== self);
    openCompose({ ...prefillOf(d), to: dedupe([...sender, ...others]) });
  };
  const forward = async () => {
    const files: { path: string; name: string; size: number }[] = [];
    for (const a of d.attachments.filter((x) => !x.inline)) {
      try {
        const { path } = await api.saveAttachment(a.id);
        files.push({ path, name: a.filename, size: a.size });
      } catch (e) {
        toastError(e);
      }
    }
    openCompose({
      accountId: d.account_id,
      subject: d.subject.match(/^\s*(fw|fwd):/i) ? d.subject : `Fw: ${d.subject}`,
      html: `<p></p><p>---------- 转发邮件 ---------</p>${forwardHeader(d)}${bodyHtml(d)}`,
      attachments: files,
    });
  };

  return (
    <>
      <header className="shrink-0 px-5 pb-3 pt-4">
        <div className="flex items-start gap-3">
          <Avatar name={d.from_name} email={d.from_email} size={40} />
          <div className="min-w-0 flex-1">
            <div className="flex items-center gap-1.5">
              <span className="truncate text-sm font-semibold" title={d.from_email}>
                {d.from_name || d.from_email}
              </span>
              {d.from_name && <span className="hidden truncate text-[13px] text-fg-3 sm:inline">&lt;{d.from_email}&gt;</span>}
              {d.account_label && <span className="shrink-0 rounded bg-surface-2 px-1.5 text-[11px] text-fg-3">{d.account_label}</span>}
              <span className="ml-auto shrink-0 text-[13px] text-fg-3">{fmtFullDate(d.date)}</span>
            </div>
            <Recipients d={d} />
          </div>
          <IconButton
            label={d.starred ? "取消星标" : "星标"}
            active={d.starred}
            onClick={() => void setFlags([d.id], { starred: !d.starred })}
          >
            <Star className="h-4 w-4" fill={d.starred ? "currentColor" : "none"} />
          </IconButton>
        </div>
        <div className="mt-2.5 flex items-start gap-2">
          <h2 className="min-w-0 flex-1 text-[17px] font-semibold leading-snug">{d.subject || "(无主题)"}</h2>
          {d.answered && <Tag>已回复</Tag>}
          {d.forwarded && <Tag>已转发</Tag>}
        </div>
      </header>

      <Toolbar d={d} onReply={reply} onReplyAll={replyAll} onForward={() => void forward()} />

      <div className="min-h-0 flex-1 overflow-y-auto bg-surface-2/50 px-6 py-4">
        <div className="mx-auto flex max-w-3xl flex-col overflow-hidden rounded-lg border border-line bg-white text-[#1b1d21] shadow-sm">
          <RemoteImages d={d} />
          <MailFrame html={bodyHtml(d)} remote={remoteAllowed(d.id)} />
          {d.attachments.length > 0 && <Attachments d={d} />}
        </div>
        {!d.eml_available && (
          <div className="mx-auto mt-3 flex max-w-3xl items-center justify-between gap-3 rounded-lg border border-line bg-surface px-4 py-2.5 text-[13px] text-fg-2">
            <span>这封邮件只取了正文，附件和内嵌图片还没下载。</span>
            <FetchFull id={d.id} />
          </div>
        )}
      </div>
    </>
  );
}

function re(subject: string) {
  return /^\s*(re|回复):/i.test(subject) ? subject : `Re: ${subject}`;
}

function prefillOf(d: MessageDetail) {
  return {
    accountId: d.account_id,
    subject: re(d.subject),
    html: quoteHtml(d),
    inReplyTo: d.message_id,
    references: [...d.references, ...(d.message_id ? [d.message_id] : [])],
  };
}

function dedupe(list: Addr[]): Addr[] {
  const seen = new Set<string>();
  return list.filter((a) => {
    const k = a.email.toLowerCase();
    if (!k || seen.has(k)) return false;
    seen.add(k);
    return true;
  });
}

function Tag({ children }: { children: string }) {
  return <span className="mt-1 shrink-0 rounded border border-line px-1.5 py-px text-[11px] text-fg-3">{children}</span>;
}

function Recipients({ d }: { d: MessageDetail }) {
  const [open, setOpen] = useState(false);
  const names = (list: Addr[]) => list.map((a) => (a.name ? `${a.name}<${a.email}>` : a.email)).join("，") || "（无）";
  const brief = d.to.slice(0, 3).map((a) => a.name || a.email).join("、") + (d.to.length > 3 ? ` 等 ${d.to.length} 人` : "");
  return (
    <div className="mt-0.5 text-[13px] text-fg-2">
      <button type="button" onClick={() => setOpen(!open)} className="hover:text-fg" title="展开详情">
        收件人 {open ? "" : brief}
        <ChevronDown className={cn("ml-0.5 inline h-3.5 w-3.5 transition-transform", open && "rotate-180")} />
      </button>
      {open && (
        <div className="select-text mt-1 space-y-0.5 text-[13px] leading-relaxed">
          <div>收件人：{names(d.to)}</div>
          {d.cc.length > 0 && <div>抄送：{names(d.cc)}</div>}
          {d.bcc.length > 0 && <div>密送：{names(d.bcc)}</div>}
          <div className="text-fg-3">大小 {fmtSize(d.size)}</div>
        </div>
      )}
    </div>
  );
}

function Toolbar({ d, onReply, onReplyAll, onForward }: { d: MessageDetail; onReply: () => void; onReplyAll: () => void; onForward: () => void }) {
  const { setFlags, remove, move } = useMailActions();
  const folders = useFolders(d.account_id);
  const [menu, setMenu] = useState(false);
  const menuRef = useRef<HTMLDivElement>(null);
  const archive = folders.data?.find((f) => f.role === "archive" && f.id !== d.folder_id);

  useEffect(() => {
    if (!menu) return;
    const onDown = (e: MouseEvent) => {
      if (!menuRef.current?.contains(e.target as Node)) setMenu(false);
    };
    document.addEventListener("mousedown", onDown);
    return () => document.removeEventListener("mousedown", onDown);
  }, [menu]);

  const item = (icon: ReactNode, label: string, onClick: () => void, danger = false) => (
    <button
      type="button"
      onClick={onClick}
      className={cn(
        "flex h-8 items-center gap-2 rounded-md px-2.5 text-[13px] transition-colors hover:bg-surface-2",
        danger && "text-danger hover:bg-danger/10",
      )}
    >
      {icon}
      {label}
    </button>
  );

  return (
    <div className="flex h-11 shrink-0 items-center gap-0.5 border-y border-line px-3">
      {item(<Reply className="h-4 w-4" />, "回复", onReply)}
      {item(<ReplyAll className="h-4 w-4" />, "全部回复", onReplyAll)}
      {item(<Forward className="h-4 w-4" />, "转发", onForward)}
      <span className="mx-1 h-5 w-px bg-line" />
      {archive && item(<Archive className="h-4 w-4" />, "归档", () => void move([d.id], archive.id))}
      <div className="relative" ref={menuRef}>
        {item(<FolderOpen className="h-4 w-4" />, "移动到", () => setMenu(!menu))}
        {menu && (
          <div className="animate-rise absolute top-10 z-20 max-h-80 w-48 overflow-y-auto rounded-lg border border-line bg-surface p-1 shadow-lg">
            {(folders.data ?? [])
              .filter((f) => f.id !== d.folder_id)
              .map((f) => (
                <button
                  key={f.id}
                  type="button"
                  onClick={() => {
                    setMenu(false);
                    void move([d.id], f.id);
                  }}
                  className="flex h-8 w-full items-center rounded-md px-2.5 text-left text-[13px] hover:bg-surface-2"
                >
                  <span className="truncate">{f.display_name}</span>
                </button>
              ))}
          </div>
        )}
      </div>
      {item(<MailOpen className="h-4 w-4" />, "标为未读", () => void setFlags([d.id], { unread: true }))}
      <span className="flex-1" />
      {item(
        <Trash className="h-4 w-4" />,
        d.folder_role === "trash" ? "彻底删除" : "删除",
        () => void remove([d.id], d.folder_role === "trash"),
        true,
      )}
    </div>
  );
}

// 哪些邮件已经放行了远程图片（只在内存里，重开程序就恢复拦截）
const remoteOk = new Set<number>();
const remoteAllowed = (id: number) => remoteOk.has(id);

function RemoteImages({ d }: { d: MessageDetail }) {
  const [, force] = useState(0);
  if (!hasRemoteImages(d.body_html) || remoteAllowed(d.id)) return null;
  return (
    <div className="flex items-center gap-3 border-b border-[#e2e4e8] bg-[#f7f8fa] px-4 py-2 text-[13px] text-[#5b616b]">
      <Image className="h-4 w-4 shrink-0" />
      <span className="flex-1">为保护隐私，没有自动加载远程图片</span>
      <Button
        size="sm"
        onClick={() => {
          remoteOk.add(d.id);
          force((n) => n + 1);
        }}
      >
        显示图片
      </Button>
    </div>
  );
}

function FetchFull({ id }: { id: number }) {
  const qc = useQueryClient();
  const [busy, setBusy] = useState(false);
  return (
    <Button
      size="sm"
      disabled={busy}
      onClick={async () => {
        setBusy(true);
        try {
          await api.fetchFull(id);
          await qc.invalidateQueries({ queryKey: ["message", id] });
        } catch (e) {
          toastError(e);
        } finally {
          setBusy(false);
        }
      }}
    >
      下载完整邮件
    </Button>
  );
}

function Attachments({ d }: { d: MessageDetail }) {
  const pushToast = useUi((s) => s.pushToast);
  const inline = d.attachments.filter((a) => a.inline && isImage(a.filename));
  const files = d.attachments.filter((a) => !inline.includes(a));

  const saveAll = async () => {
    try {
      const picked = await open({ directory: true, multiple: false, title: "保存全部附件到" });
      const dir = Array.isArray(picked) ? picked[0] : picked;
      if (!dir) return;
      for (const a of files) {
        await api.saveAttachment(a.id, `${dir}/${a.filename}`);
      }
      pushToast({ kind: "success", text: `已保存 ${files.length} 个附件`, detail: String(dir) });
    } catch (e) {
      toastError(e);
    }
  };

  const saveOne = async (a: Attachment) => {
    try {
      const path = await save({ defaultPath: a.filename, title: "保存附件" });
      if (!path) return;
      const { path: saved } = await api.saveAttachment(a.id, path);
      pushToast({ kind: "success", text: `已保存 ${a.filename}`, detail: saved });
    } catch (e) {
      toastError(e);
    }
  };

  return (
    <div className="border-t border-[#e2e4e8] bg-[#fafbfc] px-4 py-3">
      <div className="mb-2 flex items-center gap-1.5 text-[13px] text-[#5b616b]">
        <Paperclip className="h-3.5 w-3.5" />
        附件 {files.length} 个
        {files.length > 1 && (
          <button type="button" onClick={() => void saveAll()} className="ml-auto rounded px-2 py-0.5 text-accent hover:bg-accent-soft">
            全部保存
          </button>
        )}
      </div>
      <div className="flex flex-wrap gap-2">
        {files.map((a) => (
          <div
            key={a.id}
            className="group flex max-w-xs items-center gap-2 rounded-md border border-[#e2e4e8] bg-white px-2.5 py-1.5 hover:border-[#c9cdd4]"
          >
            <FileIcon name={a.filename} />
            <div className="min-w-0">
              <button
                type="button"
                title="打开"
                onClick={() => void system.openAttachment(a.id).catch(toastError)}
                className="block max-w-56 truncate text-left text-[13px] font-medium text-[#1d4cc4] hover:underline"
              >
                {a.filename}
              </button>
              <div className="text-[11px] text-[#949aa4]">{fmtSize(a.size)}</div>
            </div>
            <button
              type="button"
              title="保存到…"
              aria-label="保存到…"
              onClick={() => void saveOne(a)}
              className="flex h-6 w-6 items-center justify-center rounded text-[#949aa4] hover:bg-[#eceef1] hover:text-[#1b1d21]"
            >
              <Download className="h-3.5 w-3.5" />
            </button>
          </div>
        ))}
      </div>
    </div>
  );
}

function FileIcon({ name }: { name: string }) {
  const ext = (name.split(".").pop() ?? "").toUpperCase().slice(0, 4);
  const color = { PDF: "#d23f31", DOC: "#2b62d9", DOCX: "#2b62d9", XLS: "#1a8f3c", XLSX: "#1a8f3c", PPT: "#d97706", PPTX: "#d97706" }[ext] ?? "#5b616b";
  return (
    <span
      className="flex h-8 w-8 shrink-0 items-center justify-center rounded text-[9px] font-bold text-white"
      style={{ background: color }}
      aria-hidden
    >
      {ext || "FILE"}
    </span>
  );
}
