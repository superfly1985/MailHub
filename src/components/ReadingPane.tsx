// 右侧阅读窗格：邮件头、操作按钮、正文、附件。
// FullMessage 同时给主窗口的阅读窗格和独立阅读窗口用。

import { useQueryClient } from "@tanstack/react-query";
import { save } from "@tauri-apps/plugin-dialog";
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

import { AttachmentPreviewModal } from "./AttachmentPreviewModal";
import { Avatar } from "./Avatar";
import { MailFrame, bodyHtml, hasRemoteImages } from "./MailFrame";
import { Button, EmptyState, IconButton, Spinner } from "./ui";
import { api, system } from "../lib/api";
import { previewKind } from "../lib/attachmentPreview";
import { cn } from "../lib/cn";
import { downloadAllAttachments } from "../lib/download";
import { folderDisplayName, fmtFullDate, fmtSize, isImage } from "../lib/format";
import { forwardPrefill, replyAllPrefill, replyPrefill } from "../lib/composePrefill";
import { useFolders, useMailActions, useMessage, useSettings } from "../lib/queries";
import { toastError, useUi } from "../lib/store";
import type { Addr, Attachment, MessageDetail } from "../lib/types";

/** `back`：设置里关掉阅读窗格时，邮件占满整栏，顶上给一个返回列表的按钮 */
export function ReadingPane({ back = false }: { back?: boolean }) {
  const id = useUi((s) => s.selectedId);
  const select = useUi((s) => s.select);
  const activeId = useUi((s) => s.selectedId);
  const { data: d, isPending, isError, error } = useMessage(id);
  return (
    // min-h-0 不能省：缺了它 section 会被正文撑开，滚动容器失去溢出，滚轮滚不动
    <section className="@container flex min-h-0 min-w-0 flex-1 flex-col bg-surface">
      {back && id !== null && (
        <div className="flex h-10 shrink-0 items-center border-b border-line px-2">
          <Button size="sm" variant="ghost" onClick={() => select(null)}>
            <ArrowLeft className="h-4 w-4" />
            返回列表
          </Button>
        </div>
      )}
      {id === null ? (
        <Placeholder />
      ) : isPending ? (
        <div className="flex flex-1 items-center justify-center text-fg-3">
          <Spinner className="h-5 w-5" />
        </div>
      ) : isError || !d ? (
        <EmptyState icon={<CircleX />} title="打不开这封邮件" hint={error instanceof Error ? error.message : String(error)} />
      ) : (
        <FullMessage key={id} d={d} active={activeId === id} />
      )}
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
          ↑ ↓ 切换邮件 · R 回复 · A 全部回复 · F 转发
          <br />
          U 标为未读 · / 搜索 · Delete 删除
          <br />
          搜索框支持 from: to: subject: is:unread has:attachment after:2026-01-01
        </>
      }
    />
  );
}

/** 一封邮件的完整阅读视图。`active` 只在主窗口里表示"正是当前选中的这封"，用来触发标已读 */
export function FullMessage({ d, active }: { d: MessageDetail; active: boolean }) {
  const { setFlags } = useMailActions();
  const settings = useSettings();
  const openCompose = useUi((s) => s.openCompose);

  // 打开即标已读（可在设置里关，或延迟一下——快速翻邮件时不会全被标掉）
  const unread = d.unread;
  const markRead = settings.data?.mark_read_on_open ?? true;
  const delay = settings.data?.mark_read_delay_ms ?? 800;
  useEffect(() => {
    if (!unread || !markRead || !active) return;
    const t = window.setTimeout(() => {
      void setFlags([d.id], { unread: false });
    }, delay);
    return () => window.clearTimeout(t);
    // 只在刚打开这封邮件时计时
  }, [d.id, unread, markRead, delay, active]);

  const reply = () => openCompose(replyPrefill(d));
  const replyAll = () => openCompose(replyAllPrefill(d));
  const forward = async () => openCompose(await forwardPrefill(d));

  return (
    <>
      <header className="shrink-0 px-5 pb-3 pt-4">
        <div className="flex items-start gap-3">
          <Avatar name={d.from_name} email={d.from_email} size={40} />
          <div className="min-w-0 flex-1">
            <div className="flex items-center gap-1.5">
              <span className="min-w-0 truncate text-sm font-semibold" title={d.from_email}>
                {d.from_name || d.from_email}
              </span>
              {d.from_name && (
                <span className="hidden min-w-0 truncate text-[0.929rem] text-fg-3 @min-[32rem]:inline">&lt;{d.from_email}&gt;</span>
              )}
              {d.account_label && <span className="shrink-0 rounded bg-surface-2 px-1.5 text-[0.786rem] text-fg-3">{d.account_label}</span>}
              <span className="ml-auto shrink-0 text-[0.929rem] text-fg-3">{fmtFullDate(d.date)}</span>
            </div>
            <div className="mt-0.5 flex min-w-0 flex-wrap items-center gap-x-1.5 text-[0.929rem] text-fg-2">
              {d.from_name && (
                <>
                  <span className="hidden min-w-0 truncate @max-[32rem]:inline" title={d.from_email}>
                    &lt;{d.from_email}&gt;
                  </span>
                  <span className="hidden shrink-0 @max-[32rem]:inline" aria-hidden="true">
                    ·
                  </span>
                </>
              )}
              <Recipients d={d} />
            </div>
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
          <h2 className="min-w-0 flex-1 text-[1.214rem] font-semibold leading-snug">{d.subject || "(无主题)"}</h2>
          {d.answered && <Tag>已回复</Tag>}
          {d.forwarded && <Tag>已转发</Tag>}
        </div>
      </header>

      <Toolbar d={d} onReply={reply} onReplyAll={replyAll} onForward={() => void forward()} />

      {/* overflow-x-hidden：个别邮件里有超宽的定宽元素，别让它把整个页面顶出横向滚动 */}
      <div className="min-h-0 flex-1 overflow-y-auto overflow-x-hidden bg-surface-2/50 px-6 py-4">
        <div className="mx-auto flex max-w-3xl flex-col overflow-hidden rounded-lg border border-line bg-[#fbfcfd] text-[#1b1d21] shadow-sm">
          <RemoteImages d={d} />
          <MailFrame html={bodyHtml(d)} remote={remoteAllowed(d.id)} />
          {d.attachments.length > 0 && <Attachments d={d} />}
        </div>
        {!d.eml_available && (
          <div className="mx-auto mt-3 flex max-w-3xl items-center justify-between gap-3 rounded-lg border border-line bg-surface px-4 py-2.5 text-[0.929rem] text-fg-2">
            <span>这封邮件只取了正文，附件和内嵌图片还没下载。</span>
            <FetchFull id={d.id} />
          </div>
        )}
      </div>
    </>
  );
}

function Tag({ children }: { children: string }) {
  return <span className="mt-1 shrink-0 rounded border border-line px-1.5 py-px text-[0.786rem] text-fg-3">{children}</span>;
}

function Recipients({ d }: { d: MessageDetail }) {
  const [open, setOpen] = useState(false);
  const names = (list: Addr[]) => list.map((a) => (a.name ? `${a.name}<${a.email}>` : a.email)).join("，") || "（无）";
  const brief = d.to.slice(0, 3).map((a) => a.name || a.email).join("、") + (d.to.length > 3 ? ` 等 ${d.to.length} 人` : "");
  return (
    <>
      {/* truncate：收件人邮箱是没有空格的长串，放任它撑宽会把页面顶出横向滚动 */}
      <button
        type="button"
        onClick={() => setOpen(!open)}
        className="block min-w-0 max-w-full truncate text-left hover:text-fg"
        title="展开详情"
      >
        收件人 {open ? "" : brief}
        <ChevronDown className={cn("ml-0.5 inline h-3.5 w-3.5 transition-transform", open && "rotate-180")} />
      </button>
      {open && (
        <div className="select-text mt-1 w-full min-w-0 space-y-0.5 text-[0.929rem] leading-relaxed">
          <div>收件人：{names(d.to)}</div>
          {d.cc.length > 0 && <div>抄送：{names(d.cc)}</div>}
          {d.bcc.length > 0 && <div>密送：{names(d.bcc)}</div>}
          <div className="text-fg-3">大小 {fmtSize(d.size)}</div>
        </div>
      )}
    </>
  );
}

function Toolbar({ d, onReply, onReplyAll, onForward }: { d: MessageDetail; onReply: () => void; onReplyAll: () => void; onForward: () => void }) {
  const { setFlags, remove, move } = useMailActions();
  const folders = useFolders(d.account_id);
  const [menu, setMenu] = useState(false);
  const menuRef = useRef<HTMLDivElement>(null);
  const archive = folders.data?.find((f) => f.role === "archive" && f.id !== d.folder_id);
  const hasFiles = d.attachments.some((a) => !a.inline);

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
      title={label}
      aria-label={label}
      className={cn(
        // 窄阅读窗格只留图标，避免中文标签被挤成两行；宽了再展开文字
        "flex h-8 w-8 shrink-0 items-center justify-center rounded-md px-0 text-[0.857rem] transition-colors hover:bg-surface-2 @min-[40rem]:w-auto @min-[40rem]:justify-start @min-[40rem]:gap-1 @min-[40rem]:px-1.5",
        danger && "text-danger hover:bg-danger/10",
      )}
    >
      {icon}
      <span className="hidden whitespace-nowrap @min-[40rem]:inline">{label}</span>
    </button>
  );

  return (
    <div className="@container shrink-0 border-y border-line">
      <div className="flex h-11 items-center gap-0 px-2 @min-[40rem]:gap-1">
        {hasFiles && item(<Download className="h-4 w-4" />, "下载附件", () => void downloadAllAttachments(d.attachments))}
        {item(<Reply className="h-4 w-4" />, "回复", onReply)}
        {item(<ReplyAll className="h-4 w-4" />, "全部回复", onReplyAll)}
        {item(<Forward className="h-4 w-4" />, "转发", onForward)}
        <span className="mx-1 h-5 w-px shrink-0 bg-line" />
        {archive && item(<Archive className="h-4 w-4" />, "归档", () => void move([d.id], archive.id))}
        <div className="relative shrink-0" ref={menuRef}>
          {item(<FolderOpen className="h-4 w-4" />, "移动到", () => setMenu(!menu))}
          {menu && (
            <div
              role="menu"
              aria-label="移动到文件夹"
              className="animate-rise absolute top-10 z-20 max-h-80 w-48 overflow-y-auto rounded-lg border border-line bg-surface p-1 shadow-lg"
            >
              {(folders.data ?? [])
                .filter((f) => f.id !== d.folder_id)
                .map((f) => (
                  <button
                    key={f.id}
                    type="button"
                    role="menuitem"
                    onClick={() => {
                      setMenu(false);
                      void move([d.id], f.id);
                    }}
                    className="flex h-8 w-full items-center rounded-md px-2.5 text-left text-[0.929rem] hover:bg-surface-2"
                  >
                    <span className="truncate">{folderDisplayName(f)}</span>
                  </button>
                ))}
            </div>
          )}
        </div>
        {item(<MailOpen className="h-4 w-4" />, "标为未读", () => void setFlags([d.id], { unread: true }))}
        <span className="min-w-0 flex-1" />
        {item(
          <Trash className="h-4 w-4" />,
          d.folder_role === "trash" ? "彻底删除" : "删除",
          () => void remove([d.id], d.folder_role === "trash"),
          true,
        )}
      </div>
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
    <div className="flex items-center gap-3 border-b border-[#e2e4e8] bg-[#f7f8fa] px-4 py-2 text-[0.929rem] text-[#5b616b]">
      <Image className="h-4 w-4 shrink-0" />
      <span className="flex-1">为保护隐私，没有自动加载远程图片</span>
      {/* 这条坐在浅色的邮件卡片上（卡片和正文不随主题翻暗），secondary 按钮会
          在深色模式下变成"深底灰字"浮在白条上，所以这里固定用主操作样式 */}
      <Button
        size="sm"
        variant="primary"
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
  const inline = d.attachments.filter((a) => a.inline && isImage(a.filename));
  const files = d.attachments.filter((a) => !inline.includes(a));
  const [preview, setPreview] = useState<{ attachment: Attachment; emlAvailable: boolean } | null>(null);

  const saveOne = async (a: Attachment) => {
    try {
      const path = await save({ defaultPath: a.filename, title: "保存附件" });
      if (!path) return;
      const { path: saved } = await api.saveAttachment(a.id, path);
      useUi.getState().pushToast({ kind: "success", text: `已保存 ${a.filename}`, detail: saved });
    } catch (e) {
      toastError(e);
    }
  };

  return (
    <div className="border-t border-[#e2e4e8] bg-[#fafbfc] px-4 py-3">
      <div className="mb-2 flex items-center gap-1.5 text-[0.929rem] text-[#5b616b]">
        <Paperclip className="h-3.5 w-3.5" />
        附件 {files.length} 个
        {files.length > 0 && (
          <button
            type="button"
            onClick={() => void downloadAllAttachments(d.attachments)}
            className="ml-auto rounded px-2 py-0.5 text-accent hover:bg-accent-soft"
            title="存到记住的目录；第一次会让你选"
          >
            全部下载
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
                title={previewKind(a.filename, a.content_type) ? "预览" : "用默认程序打开"}
                onClick={() => {
                  if (previewKind(a.filename, a.content_type)) {
                    setPreview({ attachment: a, emlAvailable: d.eml_available });
                  } else {
                    void system.openAttachment(a.id).catch(toastError);
                  }
                }}
                className="block max-w-56 truncate text-left text-[0.929rem] font-medium text-[#1d4cc4] hover:underline"
              >
                {a.filename}
              </button>
              <div className="text-[0.786rem] text-[#949aa4]">{fmtSize(a.size)}</div>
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
      {preview && (
        <AttachmentPreviewModal
          messageId={d.id}
          emlAvailable={preview.emlAvailable}
          attachment={preview.attachment}
          onClose={() => setPreview(null)}
        />
      )}
    </div>
  );
}

function FileIcon({ name }: { name: string }) {
  const ext = (name.split(".").pop() ?? "").toUpperCase().slice(0, 4);
  const color = { PDF: "#d23f31", DOC: "#2b62d9", DOCX: "#2b62d9", XLS: "#1a8f3c", XLSX: "#1a8f3c", PPT: "#d97706", PPTX: "#d97706" }[ext] ?? "#5b616b";
  return (
    <span
      className="flex h-8 w-8 shrink-0 items-center justify-center rounded text-[0.643rem] font-bold text-white"
      style={{ background: color }}
      aria-hidden
    >
      {ext || "FILE"}
    </span>
  );
}
