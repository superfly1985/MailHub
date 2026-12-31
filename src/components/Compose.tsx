// 写信窗口：收件人联想、轻量富文本工具栏、附件（选择或拖拽）、自动存草稿、Ctrl+Enter 发送。
// 写信在独立窗口里进行：点 X 或失焦只收起，草稿自动保存，切出去再切回来内容都还在。

import { useQueryClient } from "@tanstack/react-query";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import {
  Bold,
  File as FileIcon,
  Italic,
  Link,
  List,
  ListOrdered,
  Paperclip,
  RemoveFormatting,
  Strikethrough,
  Underline,
  Users,
  X,
} from "lucide-react";
import { useEffect, useRef, useState, type ReactNode } from "react";

import { AddressInput } from "./AddressInput";
import { Button, IconButton, Input, Select, Spinner } from "./ui";
import { api, system } from "../lib/api";
import { cn } from "../lib/cn";
import { fmtSize, htmlToText } from "../lib/format";
import { useAccounts, useGroups, useSendMail } from "../lib/queries";
import { toastError, useUi, type ComposePrefill } from "../lib/store";
import { finishCompose } from "../lib/windows";
import type { Addr, Draft, DraftAttachment, GroupMember } from "../lib/types";

export function ComposeWindow({ prefill }: { prefill: ComposePrefill }) {
  const d = prefill.draft;
  const accounts = useAccounts();
  const qc = useQueryClient();
  const sendMutation = useSendMail();
  const pushToast = useUi((s) => s.pushToast);

  const [accountId, setAccountId] = useState<string | null>(prefill.accountId ?? d?.account_id ?? null);
  const [to, setTo] = useState<Addr[]>(d?.to ?? prefill.to ?? []);
  const [cc, setCc] = useState<Addr[]>(d?.cc ?? prefill.cc ?? []);
  const [bcc, setBcc] = useState<Addr[]>(d?.bcc ?? prefill.bcc ?? []);
  const [showCc, setShowCc] = useState((d?.cc ?? prefill.cc ?? []).length > 0 || (d?.bcc ?? prefill.bcc ?? []).length > 0);
  const [subject, setSubject] = useState(d?.subject ?? prefill.subject ?? "");
  const [attachments, setAttachments] = useState<DraftAttachment[]>(d?.attachments ?? prefill.attachments ?? []);
  const [draftId, setDraftId] = useState<number | null>(d?.id ?? null);
  const [linking, setLinking] = useState(false);
  const [linkUrl, setLinkUrl] = useState("");
  const [dragging, setDragging] = useState(false);
  // 回复、转发、改旧草稿时开窗就带着内容，切出去就该存草稿，不用等用户再动一下
  const dirty = useRef(
    Boolean(
      d ||
        prefill.subject?.trim() ||
        prefill.html?.trim() ||
        prefill.to?.length ||
        prefill.cc?.length ||
        prefill.bcc?.length ||
        prefill.attachments?.length,
    ),
  );
  const editorRef = useRef<HTMLDivElement>(null);
  const meta = useRef({
    inReplyTo: d?.in_reply_to ?? prefill.inReplyTo ?? null,
    references: d?.references ?? prefill.references ?? [],
  });
  // 回复、转发和草稿已有正文，光标应落在正文开头；空白新邮件则从收件人开始写
  const focusBodyOnOpen = Boolean(
    d || prefill.html?.trim() || prefill.inReplyTo || (prefill.references?.length ?? 0) > 0,
  );

  const enabled = (accounts.data ?? []).filter((a) => a.enabled);
  const resolvedAccount = accountId && enabled.some((a) => a.id === accountId) ? accountId : (enabled.find((a) => a.is_default) ?? enabled[0])?.id ?? null;

  // 插入邮件组：成员按邮箱去重后追加到对应字段，就是普通多收件人，服务商全兼容
  const insertGroup = (members: GroupMember[], field: "to" | "cc" | "bcc") => {
    const setter = field === "to" ? setTo : field === "cc" ? setCc : setBcc;
    setter((cur) => {
      const have = new Set(cur.map((a) => a.email.toLowerCase()));
      return [...cur, ...members.filter((m) => m.email && !have.has(m.email.toLowerCase())).map((m) => ({ name: m.name, email: m.email }))];
    });
    markDirty();
  };

  // 初始化正文（回复/转发带着引用的原文）
  useEffect(() => {
    const editor = editorRef.current;
    if (!editor) return;
    editor.innerHTML = d?.body_html ?? prefill.html ?? "";
    if (!focusBodyOnOpen) return;
    // 显式聚焦正文再把光标放到最前面；空白新邮件不碰焦点，留给收件人输入框
    editor.focus();
    const sel = window.getSelection();
    const range = document.createRange();
    range.selectNodeContents(editor);
    range.collapse(true);
    sel?.removeAllRanges();
    sel?.addRange(range);
  }, []);

  // 窗口标题跟着主题走，多封草稿在任务栏里分得清
  useEffect(() => {
    const t = subject.trim() || "新邮件";
    document.title = t;
    void getCurrentWebviewWindow().setTitle(t).catch(() => {});
  }, [subject]);

  const bodyHtml = () => editorRef.current?.innerHTML ?? "";
  // 自动保存跑在首帧的定时器闭包里，读不到后来的 state，一律从 latest 取实时值
  const latest = useRef({ to, cc, bcc, subject, attachments, draftId, resolvedAccount });
  latest.current = { to, cc, bcc, subject, attachments, draftId, resolvedAccount };
  const isEmpty = () => {
    const cur = latest.current;
    return (
      cur.to.length === 0 &&
      cur.cc.length === 0 &&
      cur.bcc.length === 0 &&
      !cur.subject.trim() &&
      !htmlToText(bodyHtml()).trim() &&
      cur.attachments.length === 0
    );
  };
  const markDirty = () => {
    dirty.current = true;
  };

  const addFiles = (files: DraftAttachment[]) => {
    setAttachments((prev) => {
      const have = new Set(prev.map((f) => f.path));
      return [...prev, ...files.filter((f) => !have.has(f.path))];
    });
    markDirty();
  };

  // 拖文件进来：Tauri 接管了拖放，给的是本地路径
  useEffect(() => {
    let unlisten: (() => void) | undefined;
    let disposed = false;
    void getCurrentWebview()
      .onDragDropEvent((e) => {
        if (e.payload.type === "over") setDragging(true);
        else if (e.payload.type === "leave") setDragging(false);
        else {
          setDragging(false);
          void system.describeFiles(e.payload.paths).then(addFiles).catch(toastError);
        }
      })
      .then((f) => {
        if (disposed) f();
        else unlisten = f;
      });
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, []);

  // 自动存草稿
  const saveDraft = async (silent = true) => {
    const cur = latest.current;
    if (!cur.resolvedAccount || isEmpty()) return null;
    const html = bodyHtml();
    const draft: Draft = {
      id: cur.draftId,
      account_id: cur.resolvedAccount,
      to: cur.to,
      cc: cur.cc,
      bcc: cur.bcc,
      subject: cur.subject,
      body_html: html,
      body_text: htmlToText(html),
      attachments: cur.attachments,
      in_reply_to: meta.current.inReplyTo,
      references: meta.current.references,
      updated_at: 0,
    };
    try {
      const saved = await api.saveDraft(draft);
      setDraftId(saved.id ?? null);
      latest.current.draftId = saved.id ?? null;
      dirty.current = false;
      void qc.invalidateQueries({ queryKey: ["drafts"] });
      return saved;
    } catch (e) {
      if (!silent) toastError(e);
      return null;
    }
  };

  useEffect(() => {
    const t = window.setInterval(() => {
      if (dirty.current && !isEmpty()) void saveDraft();
    }, 20_000);
    // 切出去也存一把：写一半去查资料，回来草稿都在。
    // 延一拍再存：地址框失焦后 120ms 才把输入提交成收件人，立刻存会漏掉它
    let blurTimer: number | undefined;
    const onBlur = () => {
      blurTimer = window.setTimeout(() => {
        if (dirty.current && !isEmpty()) void saveDraft();
      }, 250);
    };
    window.addEventListener("blur", onBlur);
    return () => {
      window.clearInterval(t);
      window.clearTimeout(blurTimer);
      window.removeEventListener("blur", onBlur);
    };
  }, []);

  /** 收场：存好草稿后把窗口收起来（隐藏，不是销毁） */
  const settle = async () => {
    try {
      if (isEmpty()) {
        if (draftId !== null) await api.deleteDraft(draftId);
      } else {
        await saveDraft(false);
        pushToast({ kind: "info", text: "已存入草稿箱" });
      }
    } catch (e) {
      toastError(e);
    }
    await finishCompose();
  };

  const send = async () => {
    if (sendMutation.isPending) return;
    if (!resolvedAccount) {
      pushToast({ kind: "error", text: "还没有可用的邮箱账号", detail: "请先在设置里添加账号" });
      return;
    }
    if (to.length === 0 && cc.length === 0 && bcc.length === 0) {
      pushToast({ kind: "error", text: "请填写收件人" });
      return;
    }
    const html = bodyHtml();
    const text = htmlToText(html);
    if (!text && attachments.length === 0) {
      pushToast({ kind: "error", text: "请填写邮件内容或添加附件" });
      return;
    }
    await sendMutation.mutateAsync({
      account_id: resolvedAccount,
      to,
      cc,
      bcc,
      subject,
      html,
      text,
      attachments,
      in_reply_to: meta.current.inReplyTo,
      references: meta.current.references,
      draft_id: draftId,
    });
  };

  const exec = (cmd: string, value?: string) => {
    editorRef.current?.focus();
    document.execCommand(cmd, false, value);
    markDirty();
  };

  const tool = (icon: React.ReactNode, label: string, onClick: () => void, on?: boolean) => (
    <button
      type="button"
      title={label}
      aria-label={label}
      onMouseDown={(e) => e.preventDefault()}
      onClick={onClick}
      className={cn(
        "flex h-7 w-7 items-center justify-center rounded text-fg-2 transition-colors hover:bg-surface-2 hover:text-fg",
        on && "bg-accent-soft text-accent-fg",
      )}
    >
      {icon}
    </button>
  );

  const applyingLink = () => {
    const url = linkUrl.trim();
    if (!url) return;
    exec("createLink", /^https?:\/\//i.test(url) ? url : `https://${url}`);
    setLinking(false);
    setLinkUrl("");
  };

  const totalAttachmentSize = attachments.reduce((n, f) => n + f.size, 0);

  return (
    <div className="flex h-full flex-col bg-surface">
      <header className="flex h-12 shrink-0 items-center justify-between border-b border-line px-4">
        <div className="min-w-0 truncate text-[1.071rem] font-semibold">{subject.trim() || "新邮件"}</div>
        <IconButton label="收起（草稿自动保存）" onClick={() => void settle()}>
          <X className="h-4 w-4" />
        </IconButton>
      </header>

      <div
        className="flex min-h-0 flex-1 flex-col"
        onKeyDown={(e) => {
          if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) {
            e.preventDefault();
            void send();
          }
        }}
      >
        <div className="border-b border-line text-sm">
          <Row label="发件账号" htmlFor="compose-from">
            <Select id="compose-from" value={resolvedAccount ?? ""} onChange={(e) => setAccountId(e.target.value)} className="h-7 border-transparent bg-transparent hover:border-line">
              {enabled.map((a) => (
                <option key={a.id} value={a.id}>
                  {a.display_name ? `${a.display_name} ` : ""}
                  {a.email}
                </option>
              ))}
            </Select>
          </Row>
          <Row label="收件人" htmlFor="compose-to">
            <div className="flex min-w-0 items-center gap-1.5">
              <AddressInput
                id="compose-to"
                value={to}
                onChange={(next) => {
                  setTo(next);
                  markDirty();
                }}
                placeholder="姓名 <邮箱>，回车确认；输入时从通讯录联想"
                autoFocus={!focusBodyOnOpen}
                className="min-w-0 flex-1"
              />
              <GroupPicker onPick={(ms) => insertGroup(ms, "to")} />
            </div>
          </Row>
          {!showCc && (
            <div className="flex h-7 items-center pl-[5.429rem]">
              <button type="button" onClick={() => setShowCc(true)} className="text-xs text-accent hover:underline">
                添加抄送 / 密送
              </button>
            </div>
          )}
          {showCc && (
            <>
              <Row label="抄送" htmlFor="compose-cc">
                <div className="flex min-w-0 items-center gap-1.5">
                  <AddressInput
                    id="compose-cc"
                    value={cc}
                    onChange={(next) => {
                      setCc(next);
                      markDirty();
                    }}
                    placeholder="可选"
                    className="min-w-0 flex-1"
                  />
                  <GroupPicker onPick={(ms) => insertGroup(ms, "cc")} />
                </div>
              </Row>
              <Row label="密送" htmlFor="compose-bcc">
                <div className="flex min-w-0 items-center gap-1.5">
                  <AddressInput
                    id="compose-bcc"
                    value={bcc}
                    onChange={(next) => {
                      setBcc(next);
                      markDirty();
                    }}
                    placeholder="可选，其他收件人看不到"
                    className="min-w-0 flex-1"
                  />
                  <GroupPicker onPick={(ms) => insertGroup(ms, "bcc")} />
                </div>
              </Row>
            </>
          )}
          <Row label="主题" htmlFor="compose-subject">
            <Input
              id="compose-subject"
              value={subject}
              onChange={(e) => {
                setSubject(e.target.value);
                markDirty();
              }}
              placeholder="邮件主题"
              className="h-7 border-transparent bg-transparent focus:border-accent"
            />
          </Row>
        </div>

        <div className="flex h-9 shrink-0 items-center gap-0.5 border-b border-line px-2">
          {tool(<Bold className="h-4 w-4" />, "加粗", () => exec("bold"))}
          {tool(<Italic className="h-4 w-4" />, "斜体", () => exec("italic"))}
          {tool(<Underline className="h-4 w-4" />, "下划线", () => exec("underline"))}
          {tool(<Strikethrough className="h-4 w-4" />, "删除线", () => exec("strikeThrough"))}
          <span className="mx-1 h-4 w-px bg-line" />
          {tool(<List className="h-4 w-4" />, "项目符号列表", () => exec("insertUnorderedList"))}
          {tool(<ListOrdered className="h-4 w-4" />, "编号列表", () => exec("insertOrderedList"))}
          <span className="mx-1 h-4 w-px bg-line" />
          {tool(<Link className="h-4 w-4" />, "插入链接", () => {
            if (linking) applyingLink();
            else {
              setLinking(true);
              setLinkUrl("");
            }
          }, linking)}
          {linking && (
            <input
              autoFocus
              value={linkUrl}
              onChange={(e) => setLinkUrl(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter") applyingLink();
                if (e.key === "Escape") setLinking(false);
              }}
              onBlur={() => setLinking(false)}
              aria-label="链接网址"
              placeholder="网址，回车确认"
              className="h-6 w-56 rounded border border-line bg-surface px-2 text-[0.929rem] outline-none focus:border-accent"
            />
          )}
          {tool(<RemoveFormatting className="h-4 w-4" />, "清除格式", () => exec("removeFormat"))}
        </div>

        <div
          className={cn(
            "relative min-h-0 flex-1 bg-surface-2/30 transition-colors",
            dragging && "bg-accent-soft",
          )}
        >
          {/* Tailwind 的 preflight 会把 p 的段距和 ul/ol 的列表标记清零；
              这里补回和阅读页（iframe 默认样式）一致的排版，避免写信看不到段落和列表 */}
          <div
            ref={editorRef}
            contentEditable
            role="textbox"
            aria-multiline="true"
            aria-label="邮件正文"
            spellCheck={false}
            suppressContentEditableWarning
            onInput={markDirty}
            onKeyDown={(e) => {
              if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) e.preventDefault();
            }}
            className="select-text absolute inset-0 overflow-y-auto px-5 py-3 text-base leading-[1.7] outline-none [&_a]:text-accent [&_blockquote]:my-2 [&_blockquote]:border-l-[3px] [&_blockquote]:border-line [&_blockquote]:px-3.5 [&_blockquote]:py-1 [&_blockquote]:text-fg-2 [&_li]:my-0.5 [&_ol]:my-[1em] [&_ol]:list-decimal [&_ol]:pl-[40px] [&_p]:my-[1em] [&_ul]:my-[1em] [&_ul]:list-disc [&_ul]:pl-[40px]"
          />
          {dragging && (
            <div className="pointer-events-none absolute inset-2 flex items-center justify-center rounded-lg border-2 border-dashed border-accent bg-accent-soft/80 text-sm font-medium text-accent-fg">
              松手添加为附件
            </div>
          )}
        </div>

        {attachments.length > 0 && (
          <div className="flex shrink-0 flex-wrap gap-2 border-t border-line px-4 py-2.5">
            {attachments.map((f) => (
              <span key={f.path} className="flex max-w-xs items-center gap-2 rounded-md border border-line bg-surface px-2 py-1 text-[0.929rem]" title={f.path}>
                <FileIcon className="h-4 w-4 shrink-0 text-fg-3" />
                <span className="truncate">{f.name}</span>
                <span className="shrink-0 text-xs text-fg-3">{fmtSize(f.size)}</span>
                <button
                  type="button"
                  aria-label={`移除 ${f.name}`}
                  onClick={() => {
                    setAttachments((prev) => prev.filter((x) => x.path !== f.path));
                    markDirty();
                  }}
                  className="flex h-4 w-4 items-center justify-center rounded-full text-fg-3 hover:bg-surface-2 hover:text-fg"
                >
                  <X className="h-3 w-3" />
                </button>
              </span>
            ))}
            <Button size="sm" variant="ghost" onClick={() => void system.pickAttachments().then(addFiles).catch(toastError)}>
              <Paperclip className="h-3.5 w-3.5" />
              继续添加
            </Button>
          </div>
        )}
        {attachments.length === 0 && (
          <div className="flex h-9 shrink-0 items-center border-t border-line px-2">
            <Button size="sm" variant="ghost" onClick={() => void system.pickAttachments().then(addFiles).catch(toastError)}>
              <Paperclip className="h-3.5 w-3.5" />
              添加附件
            </Button>
            <span className="ml-auto pr-2 text-xs text-fg-3">也可以直接把文件拖进来</span>
          </div>
        )}
      </div>

      <footer className="flex h-14 shrink-0 items-center justify-end gap-2 border-t border-line px-5">
        <span className="mr-auto text-xs text-fg-3">{totalAttachmentSize > 0 ? `附件共 ${fmtSize(totalAttachmentSize)}` : "Ctrl+Enter 发送"}</span>
        <Button variant="ghost" onClick={() => void saveDraft(false).then(() => pushToast({ kind: "info", text: "已保存到草稿箱" }))}>
          存草稿
        </Button>
        <Button variant="primary" disabled={sendMutation.isPending} onClick={() => void send()}>
          {sendMutation.isPending && <Spinner className="h-3.5 w-3.5" />}
          {sendMutation.isPending ? "发送中…" : "发送"}
        </Button>
      </footer>
    </div>
  );
}

function Row({ label, htmlFor, children }: { label: string; htmlFor: string; children: ReactNode }) {
  return (
    <div className="flex items-center border-b border-line/70 last:border-b-0">
      <label htmlFor={htmlFor} className="w-[5.429rem] shrink-0 pl-4 text-[0.929rem] text-fg-3">
        {label}
      </label>
      <div className="min-w-0 flex-1 py-1 pr-3">{children}</div>
    </div>
  );
}

/** 行尾的邮件组按钮：点开列全部组，选一个整组插入当前字段 */
function GroupPicker({ onPick }: { onPick: (members: GroupMember[]) => void }) {
  const groups = useGroups();
  const [open, setOpen] = useState(false);
  const ref = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!open) return;
    const onDown = (e: MouseEvent) => {
      if (!ref.current?.contains(e.target as Node)) setOpen(false);
    };
    document.addEventListener("mousedown", onDown);
    return () => document.removeEventListener("mousedown", onDown);
  }, [open]);

  const list = groups.data ?? [];
  return (
    <div className="relative shrink-0" ref={ref}>
      <IconButton
        label={list.length === 0 ? "还没有邮件组（到通讯录的「邮件组」里创建）" : "插入邮件组"}
        disabled={list.length === 0}
        onClick={() => setOpen(!open)}
        className="h-6 w-6"
      >
        <Users className="h-3.5 w-3.5" />
      </IconButton>
      {open && (
        <div className="animate-rise absolute right-0 top-7 z-20 max-h-64 w-56 overflow-y-auto rounded-lg border border-line bg-surface p-1 shadow-lg">
          {list.map((g) => (
            <button
              key={g.id}
              type="button"
              onClick={() => {
                setOpen(false);
                onPick(g.members);
              }}
              className="flex h-8 w-full items-center justify-between rounded-md px-2.5 text-left text-[0.929rem] hover:bg-surface-2"
            >
              <span className="min-w-0 truncate">{g.name}</span>
              <span className="ml-2 shrink-0 text-xs text-fg-3">{g.members.length} 人</span>
            </button>
          ))}
        </div>
      )}
    </div>
  );
}
