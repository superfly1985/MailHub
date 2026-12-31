// 中间一栏：搜索、筛选、邮件列表（虚拟滚动，几万封也不卡）。

import { useVirtualizer } from "@tanstack/react-virtual";
import { ask } from "@tauri-apps/plugin-dialog";
import {
  CircleX,
  Download,
  ExternalLink,
  FileText,
  FolderOpen,
  Forward,
  Inbox,
  MailOpen,
  Paperclip,
  RefreshCw,
  Reply,
  ReplyAll,
  Search,
  Star,
  Trash,
  X,
} from "lucide-react";
import { useQueryClient } from "@tanstack/react-query";
import { Fragment, memo, useEffect, useMemo, useRef, useState } from "react";

import { Avatar } from "./Avatar";
import { ContextMenu, type MenuItem } from "./ContextMenu";
import { Button, Checkbox, EmptyState, IconButton, Spinner } from "./ui";
import { cn } from "../lib/cn";
import { folderDisplayName, fmtDate, fmtRelative } from "../lib/format";
import { tagColor } from "../lib/tags";
import { api } from "../lib/api";
import { downloadAllAttachments } from "../lib/download";
import { forwardPrefill, replyAllPrefill, replyPrefill } from "../lib/composePrefill";
import { useAccounts, useDrafts, useFolders, useLocalFolders, useMailActions, useMessages } from "../lib/queries";
import { selectRange } from "../lib/selection";
import { hasBlockingOverlay, isEditableTarget, resolveListShortcut } from "../lib/shortcuts";
import { toastError, useUi, type ComposePrefill, type QuickFilter } from "../lib/store";
import { openReaderWindow } from "../lib/windows";
import type { Draft, Folder as FolderT, LocalFolder, MessageDetail, MessageSummary } from "../lib/types";

/** 行高初值：三行文字加内边距的自然高度。只是给未渲染区域的滚动条一个估计，实际高度渲染后逐行实测 */
const ROW_HEIGHT_ESTIMATE = 81;

const FILTERS: { key: QuickFilter; label: string }[] = [
  { key: "all", label: "全部" },
  { key: "unread", label: "未读" },
  { key: "starred", label: "星标" },
  { key: "attachments", label: "附件" },
];

function localFolderPath(folders: LocalFolder[], folder: LocalFolder): string {
  const names = [folder.name];
  const seen = new Set([folder.id]);
  let parent = folder.parent_id;
  while (parent !== null && !seen.has(parent)) {
    const p = folders.find((f) => f.id === parent);
    if (!p) break;
    seen.add(p.id);
    names.unshift(p.name);
    parent = p.parent_id;
  }
  return names.join(" / ");
}

export function MessageList() {
  const selection = useUi((s) => s.selection);
  return (
    // min-h-0 不能省：否则 section 的自动最小高度会撑到列表全部内容，容器失去溢出，滚轮滚不动
    <section className="@container flex min-h-0 min-w-0 flex-1 flex-col border-r border-line bg-surface">
      <ListHeader />
      <BulkActions />
      {selection.drafts ? <DraftList /> : <MessageRows />}
    </section>
  );
}

function ListHeader() {
  const title = useUi((s) => s.selection.title);
  const isDrafts = useUi((s) => s.selection.drafts);
  const query = useUi((s) => s.query);
  const setQuery = useUi((s) => s.setQuery);
  const filter = useUi((s) => s.filter);
  const setFilter = useUi((s) => s.setFilter);
  const pushToast = useUi((s) => s.pushToast);
  const selectedIds = useUi((s) => s.selectedIds);
  const addSelected = useUi((s) => s.addSelected);
  const clearSelected = useUi((s) => s.clearSelected);
  const { data } = useMessages();
  const [syncing, setSyncing] = useState(false);
  const busy = useRef(false);
  const messages = data?.messages ?? [];
  const allSelected = messages.length > 0 && messages.every((m) => selectedIds.has(m.id));

  const sync = async () => {
    if (busy.current) return;
    busy.current = true;
    setSyncing(true);
    try {
      const reports = await api.sync();
      const failed = reports.filter((r) => !r.ok);
      if (failed.length) {
        pushToast({ kind: "warning", text: "部分账号同步失败", detail: failed.map((r) => r.error ?? "").join("；") });
      } else {
        pushToast({ kind: "success", text: "同步完成", detail: reports.reduce((n, r) => n + r.new_messages, 0) + " 封新邮件" });
      }
    } catch (e) {
      toastError(e);
    } finally {
      busy.current = false;
      setSyncing(false);
    }
  };

  return (
    <div className="shrink-0 border-b border-line">
      <div className="group flex h-12 items-center gap-2 px-4">
        <h1 className="min-w-0 flex-1 truncate text-[1.071rem] font-semibold">{title}</h1>
        {!isDrafts && messages.length > 0 && (
          <span
            className={cn(
              "flex shrink-0 items-center transition-opacity",
              selectedIds.size > 0
                ? "opacity-100"
                : "opacity-0 focus-within:opacity-100 group-hover:opacity-100",
            )}
          >
            <Checkbox
              checked={allSelected}
              onChange={(next) => (next ? addSelected(messages.map((m) => m.id)) : clearSelected())}
              ariaLabel={allSelected ? "取消全选当前列表" : "全选当前列表"}
              title={allSelected ? "取消全选当前列表" : `全选当前已加载的 ${messages.length} 封邮件`}
            />
          </span>
        )}
        {data && <span className="shrink-0 text-xs tabular-nums text-fg-3">{data.total} 封</span>}
        <Button size="sm" variant="ghost" onClick={sync} aria-label="立即同步" title="立即同步">
          <RefreshCw className={cn("h-4 w-4", syncing && "animate-spin-slow")} />
        </Button>
      </div>
      <div className="flex flex-col gap-1.5 px-3 py-2 @min-[24rem]:h-11 @min-[24rem]:flex-row @min-[24rem]:items-center @min-[24rem]:gap-2 @min-[24rem]:py-0">
        <div className="flex h-7 min-w-0 flex-1 items-center gap-2 rounded-md bg-surface-2 px-2.5 focus-within:ring-2 focus-within:ring-accent/30">
          <Search className="h-3.5 w-3.5 shrink-0 text-fg-3" />
          <input
            id="mail-search"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder="搜索邮件，如 from:张三 is:unread"
            spellCheck={false}
            className="min-w-0 flex-1 bg-transparent text-[0.929rem] outline-none placeholder:text-fg-3"
          />
          {query && (
            <button type="button" aria-label="清除搜索" onClick={() => setQuery("")} className="text-fg-3 hover:text-fg">
              <CircleX className="h-3.5 w-3.5" />
            </button>
          )}
        </div>
        <div className="flex shrink-0 self-start rounded-md bg-surface-2 p-0.5 @min-[24rem]:self-auto">
          {FILTERS.map((f) => (
            <button
              key={f.key}
              type="button"
              onClick={() => setFilter(f.key)}
              className={cn(
                "h-6 rounded px-2.5 text-[0.929rem] transition-colors",
                filter === f.key ? "bg-surface font-medium shadow-sm" : "text-fg-2 hover:text-fg",
              )}
            >
              {f.label}
            </button>
          ))}
        </div>
      </div>
    </div>
  );
}

/** 勾选多封邮件后出现的批量操作条 */
function BulkActions() {
  const selectedIds = useUi((s) => s.selectedIds);
  const clearSelected = useUi((s) => s.clearSelected);
  const { data } = useMessages();
  const localFolders = useLocalFolders();
  const { setFlags, remove, move, setLocalFolders } = useMailActions();
  const [busy, setBusy] = useState(false);
  const [moveOpen, setMoveOpen] = useState(false);
  const [moreOpen, setMoreOpen] = useState(false);
  const menuRef = useRef<HTMLDivElement>(null);
  const moreRef = useRef<HTMLDivElement>(null);

  const selected = useMemo(
    () => (data?.messages ?? []).filter((m) => selectedIds.has(m.id)),
    [data, selectedIds],
  );
  const accountIds = useMemo(() => [...new Set(selected.map((m) => m.account_id))], [selected]);
  const accountId = accountIds.length === 1 ? accountIds[0] : null;
  const folders = useFolders(accountId);
  const ids = selected.map((m) => m.id);

  useEffect(() => {
    setMoveOpen(false);
    setMoreOpen(false);
  }, [selectedIds]);

  useEffect(() => {
    if (!moveOpen && !moreOpen) return;
    const onDown = (e: MouseEvent) => {
      if (!menuRef.current?.contains(e.target as Node)) setMoveOpen(false);
      if (!moreRef.current?.contains(e.target as Node)) setMoreOpen(false);
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !e.isComposing) {
        setMoveOpen(false);
        setMoreOpen(false);
      }
    };
    document.addEventListener("mousedown", onDown);
    window.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("mousedown", onDown);
      window.removeEventListener("keydown", onKey);
    };
  }, [moveOpen, moreOpen]);

  if (selectedIds.size === 0 || selected.length === 0) return null;

  const run = async (action: () => Promise<void>) => {
    if (busy) return;
    setBusy(true);
    try {
      await action();
    } finally {
      setBusy(false);
    }
  };
  const actionClass =
    "inline-flex h-7 shrink-0 items-center whitespace-nowrap rounded-md px-1 text-xs transition-colors hover:bg-surface-2 disabled:pointer-events-none disabled:opacity-45 @min-[23rem]:px-2";
  const menuItemClass =
    "flex h-8 w-full items-center rounded-md px-2.5 text-left text-[0.929rem] hover:bg-surface-2 disabled:opacity-45";
  const moveTitle =
    accountIds.length > 1 ? "所选邮件属于不同账号，不能一起移动" : "移动到服务器文件夹";
  const deleteSelected = async () => {
    const trashCount = selected.filter((m) => m.folder_role === "trash").length;
    if (trashCount > 0) {
      const yes = await ask(
        `所选邮件中有 ${trashCount} 封已在“已删除”中，继续会彻底删除且无法恢复；其余邮件会移到“已删除”。`,
        { title: "删除邮件", kind: "warning", okLabel: "删除", cancelLabel: "取消" },
      );
      if (!yes) return;
    }
    await run(() => remove(ids));
  };

  return (
    <div
      className="flex items-center gap-0.5 border-b border-line bg-accent-soft/60 px-2 py-1.5 @min-[23rem]:gap-1 @min-[23rem]:px-3"
      role="toolbar"
      aria-label="批量操作"
    >
      <span className="mr-0.5 shrink-0 whitespace-nowrap text-xs font-medium tabular-nums text-accent-fg">
        已选 {selected.length} 封
      </span>
      <button type="button" disabled={busy} className={actionClass} onClick={() => void run(() => setFlags(ids, { unread: false }))}>
        标为已读
      </button>
      <button type="button" disabled={busy} className={actionClass} onClick={() => void run(() => setFlags(ids, { unread: true }))}>
        标为未读
      </button>
      <div className="relative shrink-0" ref={menuRef}>
        <button
          type="button"
          disabled={busy || !accountId}
          title={moveTitle}
          className={actionClass}
          onClick={() => {
            setMoveOpen((v) => !v);
            setMoreOpen(false);
          }}
        >
          移动到
        </button>
        {moveOpen && accountId && (
          <div
            role="menu"
            aria-label="移动到文件夹"
            className="animate-rise absolute left-0 top-8 z-30 max-h-72 w-48 overflow-y-auto rounded-lg border border-line bg-surface p-1 shadow-lg"
          >
            {folders.isPending ? (
              <div className="px-2 py-1.5 text-xs text-fg-3">加载中…</div>
            ) : (folders.data ?? []).length === 0 ? (
              <div className="px-2 py-1.5 text-xs text-fg-3">没有可用文件夹</div>
            ) : (
              (folders.data ?? []).map((f) => (
                <button
                  key={f.id}
                  type="button"
                  role="menuitem"
                  disabled={busy}
                  onClick={() => {
                    setMoveOpen(false);
                    void run(() => move(ids, f.id));
                  }}
                  className={menuItemClass}
                >
                  <span className="truncate">{folderDisplayName(f)}</span>
                </button>
              ))
            )}
          </div>
        )}
      </div>
      <div className="relative shrink-0" ref={moreRef}>
        <button
          type="button"
          disabled={busy}
          aria-haspopup="menu"
          aria-expanded={moreOpen}
          title="更多批量操作"
          className={actionClass}
          onClick={() => {
            setMoreOpen((v) => !v);
            setMoveOpen(false);
          }}
        >
          更多
        </button>
        {moreOpen && (
          <div
            role="menu"
            aria-label="更多批量操作"
            className="animate-rise absolute right-0 top-8 z-30 max-h-80 w-52 overflow-y-auto rounded-lg border border-line bg-surface p-1 shadow-lg"
          >
            <button
              type="button"
              role="menuitem"
              disabled={busy}
              className={menuItemClass}
              onClick={() => {
                setMoreOpen(false);
                void run(() => setFlags(ids, { starred: true }));
              }}
            >
              星标
            </button>
            <button
              type="button"
              role="menuitem"
              disabled={busy}
              className={menuItemClass}
              onClick={() => {
                setMoreOpen(false);
                void run(() => setFlags(ids, { starred: false }));
              }}
            >
              取消星标
            </button>
            <div role="separator" className="my-1 border-t border-line" />
            {(["add", "remove"] as const).map((kind) => (
              <Fragment key={kind}>
                <div className="px-2.5 pb-0.5 pt-1.5 text-xs text-fg-3">
                  {kind === "add" ? "加入本地文件夹" : "移出本地文件夹"}
                </div>
                {localFolders.isPending ? (
                  <div className="px-2.5 py-1 text-[0.857rem] text-fg-3">加载中…</div>
                ) : (localFolders.data ?? []).length === 0 ? (
                  <div className="px-2.5 py-1 text-[0.857rem] text-fg-3">还没有本地文件夹</div>
                ) : (
                  (localFolders.data ?? []).map((f) => (
                    <button
                      key={f.id}
                      type="button"
                      role="menuitem"
                      disabled={busy}
                      className={menuItemClass}
                      onClick={() => {
                        setMoreOpen(false);
                        void run(() => setLocalFolders(ids, f.id, kind === "add"));
                      }}
                    >
                      <span className="truncate">{localFolderPath(localFolders.data ?? [], f)}</span>
                    </button>
                  ))
                )}
                {kind === "add" && <div role="separator" className="my-1 border-t border-line" />}
              </Fragment>
            ))}
            <div role="separator" className="my-1 border-t border-line" />
            <button
              type="button"
              role="menuitem"
              disabled={busy}
              className={cn(menuItemClass, "text-danger hover:bg-danger/10")}
              onClick={() => {
                setMoreOpen(false);
                void deleteSelected();
              }}
            >
              删除
            </button>
          </div>
        )}
      </div>
      <IconButton size="sm" label="取消选择" className="ml-auto" disabled={busy} onClick={clearSelected}>
        <X className="h-3.5 w-3.5" />
      </IconButton>
    </div>
  );
}

function MessageRows() {
  const { data, isPending, isError, error } = useMessages();
  const selectedId = useUi((s) => s.selectedId);
  const selectedIds = useUi((s) => s.selectedIds);
  const select = useUi((s) => s.select);
  const toggleSelected = useUi((s) => s.toggleSelected);
  const addSelected = useUi((s) => s.addSelected);
  const query = useUi((s) => s.query);
  const scope = useUi((s) => s.selection.scope);
  const accounts = useAccounts();
  const { remove, setFlags } = useMailActions();
  const anchorRef = useRef<number | null>(null);
  const showAccount = scope === "all" && (accounts.data?.length ?? 0) > 1;

  // 右键菜单：一条列表同时只开一个；"移动到"的文件夹列表懒加载
  const [menu, setMenu] = useState<{ x: number; y: number; m: MessageSummary; folders: FolderT[] | null } | null>(null);
  const openMenu = (e: React.MouseEvent, m: MessageSummary) => {
    e.preventDefault();
    e.stopPropagation();
    setMenu({ x: e.clientX, y: e.clientY, m, folders: null });
    void api
      .folders(m.account_id)
      .then((folders) => setMenu((cur) => (cur && cur.m.id === m.id ? { ...cur, folders } : cur)))
      .catch(() => {});
  };

  const parentRef = useRef<HTMLDivElement>(null);
  const messages = useMemo(() => data?.messages ?? [], [data]);
  const messagesRef = useRef(messages);
  messagesRef.current = messages;

  const virtualizer = useVirtualizer({
    count: messages.length,
    getScrollElement: () => parentRef.current,
    estimateSize: () => ROW_HEIGHT_ESTIMATE,
    // 高度缓存按邮件 id 对齐：列表刷新（已读、星标）后各行实测高度不串位
    getItemKey: (i) => messages[i].id,
    overscan: 10,
  });

  // 换文件夹回到顶部；用键盘上下选时让选中行保持在视野里
  const listKey = useUi((s) => `${s.selection.scope}|${s.selection.folderId ?? ""}|${s.selection.role ?? ""}|${s.selection.starred ? 1 : ""}|${s.query}`);
  useEffect(() => {
    parentRef.current?.scrollTo({ top: 0 });
    anchorRef.current = null;
  }, [listKey]);
  useEffect(() => {
    const idx = messagesRef.current.findIndex((m) => m.id === selectedId);
    if (idx >= 0) virtualizer.scrollToIndex(idx, { align: "auto" });
  }, [selectedId, virtualizer]);

  // 列表刷新后去掉已经不在当前结果里的勾选项
  useEffect(() => {
    const ui = useUi.getState();
    if (ui.selectedIds.size > 0) ui.retainSelected(messages.map((m) => m.id));
  }, [messages]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const ui = useUi.getState();
      if (ui.settingsOpen || ui.page !== "mail") return;
      const action = resolveListShortcut(e, {
        blocked: hasBlockingOverlay(document),
        editable: isEditableTarget(e.target),
      });
      if (!action) return;

      if (action === "search") {
        e.preventDefault();
        const input = document.getElementById("mail-search") as HTMLInputElement | null;
        input?.focus();
        input?.select();
        return;
      }

      const msgs = messagesRef.current;
      if (!msgs.length) return;
      const idx = msgs.findIndex((m) => m.id === ui.selectedId);
      if (action === "down") {
        e.preventDefault();
        ui.select(msgs[Math.min(idx + 1, msgs.length - 1)].id);
        return;
      }
      if (action === "up") {
        e.preventDefault();
        ui.select(msgs[Math.max(idx - 1, 0)].id);
        return;
      }

      const checked = msgs.filter((m) => ui.selectedIds.has(m.id)).map((m) => m.id);
      const targets = checked.length ? checked : idx >= 0 ? [msgs[idx].id] : [];
      if (!targets.length) return;

      if (action === "delete") {
        e.preventDefault();
        const trashCount = msgs.filter((m) => targets.includes(m.id) && m.folder_role === "trash").length;
        const runDelete = async () => {
          if (trashCount > 0) {
            const yes = await ask(
              `所选邮件中有 ${trashCount} 封已在“已删除”中，继续会彻底删除且无法恢复；其余邮件会移到“已删除”。`,
              { title: "删除邮件", kind: "warning", okLabel: "删除", cancelLabel: "取消" },
            );
            if (!yes) return;
          }
          await remove(targets);
        };
        void runDelete();
        return;
      }
      if (action === "unread") {
        e.preventDefault();
        void setFlags(targets, { unread: true });
        return;
      }
      // 多选时回复/转发目标不明确，不猜第一封
      if (targets.length !== 1) return;
      const targetId = targets[0];
      const composeFrom = async (build: (d: MessageDetail) => ComposePrefill | Promise<ComposePrefill>) => {
        try {
          const d = await api.message(targetId);
          ui.openCompose(await build(d));
        } catch (err) {
          toastError(err);
        }
      };
      if (action === "reply") {
        e.preventDefault();
        void composeFrom(replyPrefill);
      } else if (action === "reply_all") {
        e.preventDefault();
        void composeFrom(replyAllPrefill);
      } else if (action === "forward") {
        e.preventDefault();
        void composeFrom(forwardPrefill);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [remove, setFlags]);

  const toggleRow = (id: number, extend: boolean) => {
    if (extend) {
      const anchor = anchorRef.current;
      if (anchor !== null) {
        addSelected(selectRange(messages.map((m) => m.id), anchor, id));
        return;
      }
    }
    toggleSelected(id);
    anchorRef.current = id;
  };


  if (isPending) {
    return (
      <div className="flex flex-1 items-center justify-center text-fg-3">
        <Spinner className="h-5 w-5" />
      </div>
    );
  }
  if (isError) {
    return <EmptyState icon={<CircleX />} title="读取邮件列表失败" hint={error instanceof Error ? error.message : String(error)} />;
  }
  if (messages.length === 0) {
    const empty: Partial<Record<string, [string, string?]>> = {
      inbox: ["收件箱是空的", "新邮件会自动出现在这里"],
      sent: ["没有已发送的邮件", "发出去的信会显示在这里"],
      drafts: ["服务器上没有草稿", "MailHub 里写的草稿在左侧“草稿箱”中"],
      trash: ["已删除是空的"],
      junk: ["没有垃圾邮件"],
      starred: ["还没有星标邮件", "点亮行尾日期旁的星标，重要的信就集中在这里"],
    };
    if (query.trim()) {
      return <EmptyState icon={<Search />} title="没有匹配的邮件" hint="换个关键词，或试试 from:张三 is:unread has:attachment 这类写法" />;
    }
    const s = useUi.getState();
    if (s.selection.localFolderId && s.filter === "all") {
      return (
        <EmptyState
          icon={<Inbox />}
          title="这个本地文件夹里还没有邮件"
          hint="勾选邮件后用“加入本地文件夹”归进来，也可以在设置里新建收信规则自动归类"
        />
      );
    }
    const [title, hint] = empty[s.selection.starred || s.filter === "starred" ? "starred" : (s.selection.role ?? "")] ?? ["这里还没有邮件", undefined];
    return <EmptyState icon={<Inbox />} title={title} hint={hint} />;
  }

  return (
    <div ref={parentRef} className="min-h-0 flex-1 overflow-y-auto">
      <div style={{ height: virtualizer.getTotalSize(), position: "relative" }}>
        {virtualizer.getVirtualItems().map((v) => {
          const m = messages[v.index];
          return (
            <div
              key={m.id}
              data-index={v.index}
              ref={virtualizer.measureElement}
              style={{ position: "absolute", top: 0, left: 0, width: "100%", transform: `translateY(${v.start}px)` }}
              onContextMenu={(e) => openMenu(e, m)}
            >
              <MessageRow
                message={m}
                selected={m.id === selectedId}
                checked={selectedIds.has(m.id)}
                selecting={selectedIds.size > 0}
                showAccount={showAccount}
                onSelect={(extend) => (extend ? toggleRow(m.id, true) : select(m.id))}
                onToggle={(extend) => toggleRow(m.id, extend)}
                onOpenWindow={() => openReaderWindow(m.id)}
              />
            </div>
          );
        })}
      </div>
      {data && data.total > messages.length && (
        <div className="flex justify-center py-3">
          <Button size="sm" onClick={() => useUi.getState().loadMore()}>
            加载更多（还有 {data.total - messages.length} 封）
          </Button>
        </div>
      )}
      {menu && <MessageContextMenu menu={menu} onClose={() => setMenu(null)} />}
    </div>
  );
}

/** 右键菜单：回复、转发、移动、已读、星标、删除、独立窗口打开 */
function MessageContextMenu({
  menu,
  onClose,
}: {
  menu: { x: number; y: number; m: MessageSummary; folders: FolderT[] | null };
  onClose: () => void;
}) {
  const openCompose = useUi((s) => s.openCompose);
  const { setFlags, remove, move } = useMailActions();
  const m = menu.m;

  // 回复/转发要先拿到全文（引用原文、附件），点下去才去取
  const withDetail = (build: (d: MessageDetail) => ComposePrefill | Promise<ComposePrefill>) => async () => {
    try {
      const d = await api.message(m.id);
      openCompose(await build(d));
    } catch (e) {
      toastError(e);
    }
  };

  const items: MenuItem[] = [
    { icon: <Reply />, label: "回复", onClick: withDetail(replyPrefill) },
    { icon: <ReplyAll />, label: "全部回复", onClick: withDetail(replyAllPrefill) },
    { icon: <Forward />, label: "转发", onClick: withDetail(forwardPrefill) },
    { separator: true, label: "" },
    { icon: <ExternalLink />, label: "在独立窗口中打开", onClick: () => openReaderWindow(m.id) },
    { separator: true, label: "" },
    {
      icon: <FolderOpen />,
      label: "移动到",
      sub: (menu.folders ?? [])
        .filter((f) => f.id !== m.folder_id)
        .map((f) => ({ label: folderDisplayName(f), onClick: () => void move([m.id], f.id) })),
    },
    { icon: <MailOpen />, label: m.unread ? "标为已读" : "标为未读", onClick: () => void setFlags([m.id], { unread: !m.unread }) },
    { icon: <Star />, label: m.starred ? "取消星标" : "星标", onClick: () => void setFlags([m.id], { starred: !m.starred }) },
    { separator: true, label: "" },
    {
      icon: <Trash />,
      label: m.folder_role === "trash" ? "彻底删除" : "删除",
      danger: true,
      onClick: () => void remove([m.id], m.folder_role === "trash"),
    },
  ];

  return <ContextMenu x={menu.x} y={menu.y} items={items} onClose={onClose} />;
}

const MessageRow = memo(function MessageRow({
  message: m,
  selected,
  checked,
  selecting,
  showAccount,
  onSelect,
  onToggle,
  onOpenWindow,
}: {
  message: MessageSummary;
  selected: boolean;
  checked: boolean;
  /** 列表里有任意一封被勾选：所有行的复选框保持可见，方便继续多选 */
  selecting: boolean;
  showAccount: boolean;
  onSelect: (extend: boolean) => void;
  onToggle: (extend: boolean) => void;
  /** 双击 = 在独立窗口里读 */
  onOpenWindow: () => void;
}) {
  const { setFlags, remove } = useMailActions();
  const outgoing = m.folder_role === "sent";
  const who = outgoing
    ? m.to.length
      ? m.to.map((a) => a.name || a.email).join("、")
      : "(无收件人)"
    : m.from_name || m.from_email;
  const whoEmail = outgoing ? m.to[0]?.email ?? "" : m.from_email;

  const download = async () => {
    try {
      const d = await api.message(m.id);
      await downloadAllAttachments(d.attachments);
    } catch (e) {
      toastError(e);
    }
  };

  return (
    <div
      role="option"
      aria-selected={selected}
      onClick={(e) => onSelect(e.shiftKey)}
      onDoubleClick={onOpenWindow}
      className={cn(
        "group relative flex cursor-default gap-2.5 border-b border-line/60 px-3 py-2.5 transition-colors duration-75",
        selected ? "bg-accent-soft" : "hover:bg-surface-2/70",
      )}
    >
      {/* 未读竖条：光靠字重和颜色区分已读未读不够醒目 */}
      {m.unread && <span className="absolute inset-y-0 left-0 w-[3px] shrink-0 bg-accent" aria-hidden />}
      <span
        className={cn(
          "mt-2.5 flex h-5 w-5 shrink-0 items-center justify-center transition-opacity",
          checked
            ? "opacity-100"
            : selecting
              ? "opacity-70 group-hover:opacity-100"
              : "opacity-0 focus-within:opacity-100 group-hover:opacity-100",
        )}
        onClickCapture={(e) => {
          if (e.shiftKey) {
            e.preventDefault();
            e.stopPropagation();
            onToggle(true);
          }
        }}
        onClick={(e) => e.stopPropagation()}
        onDoubleClick={(e) => e.stopPropagation()}
        title="选择邮件"
      >
        <Checkbox
          checked={checked}
          onChange={() => onToggle(false)}
          ariaLabel={checked ? "取消选择邮件" : "选择邮件"}
        />
      </span>

      <Avatar name={who} email={whoEmail} size={36} className="mt-1.5" />

      <div className="min-w-0 flex-1">
        <div className="flex items-center gap-1.5">
          <span className={cn("min-w-0 truncate text-sm", m.unread ? "font-semibold text-fg" : "text-fg-2")}>{who}</span>
          {/* 分类标签：收件标发件人的、已发送标第一个收件人的、自己发的标「自己」 */}
          {m.sender_tag ? (
            <span
              className={cn("max-w-24 shrink-0 truncate rounded px-1.5 py-px text-xs leading-4", tagColor(m.sender_tag))}
              title={m.sender_tag}
            >
              {m.sender_tag}
            </span>
          ) : (
            m.sender_is_self && (
              <span
                className="shrink-0 rounded bg-accent/10 px-1.5 py-px text-xs leading-4 text-accent"
                title="本机自己的账号发出"
              >
                自己
              </span>
            )
          )}
          {showAccount && m.account_label && (
            <span
              className="max-w-28 shrink-0 truncate rounded bg-surface-2 px-1.5 py-px text-xs leading-4 text-fg-2 ring-1 ring-inset ring-line @max-[24rem]:hidden"
              title={m.account_email}
            >
              {m.account_label}
            </span>
          )}
          <div className="relative ml-auto flex shrink-0 items-center gap-1">
            <span className="shrink-0 text-xs tabular-nums text-fg-3">{fmtDate(m.date)}</span>
            <button
              type="button"
              aria-label={m.starred ? "取消星标" : "标为星标"}
              title={m.starred ? "取消星标" : "星标"}
              onClick={(e) => {
                e.stopPropagation();
                void setFlags([m.id], { starred: !m.starred });
              }}
              onDoubleClick={(e) => e.stopPropagation()}
              className={cn(
                "relative z-10 flex h-5 w-5 shrink-0 items-center justify-center rounded transition-colors",
                m.starred ? "text-warning hover:bg-surface-2" : "text-fg-3 hover:bg-surface-2 hover:text-fg-2",
              )}
            >
              <Star className="h-4 w-4" fill={m.starred ? "currentColor" : "none"} />
            </button>
            <div
              className="absolute right-full top-1/2 z-20 mr-1.5 hidden -translate-y-1/2 items-center gap-0.5 rounded-md border border-line bg-surface p-0.5 shadow-sm group-hover:flex"
              onClick={(e) => e.stopPropagation()}
              onDoubleClick={(e) => e.stopPropagation()}
            >
              {m.has_attachments && (
                <button
                  type="button"
                  title="下载附件"
                  aria-label="下载附件"
                  onClick={() => void download()}
                  className="flex h-6 w-6 items-center justify-center rounded text-fg-2 hover:bg-surface-2 hover:text-fg"
                >
                  <Download className="h-3.5 w-3.5" />
                </button>
              )}
              <button
                type="button"
                title={m.unread ? "标为已读" : "标为未读"}
                aria-label={m.unread ? "标为已读" : "标为未读"}
                onClick={() => void setFlags([m.id], { unread: !m.unread })}
                className="flex h-6 w-6 items-center justify-center rounded text-fg-2 hover:bg-surface-2 hover:text-fg"
              >
                {m.unread ? <MailOpen className="h-3.5 w-3.5" /> : <span className="h-2 w-2 rounded-full bg-accent" />}
              </button>
              <button
                type="button"
                title="删除"
                aria-label="删除"
                onClick={() => void remove([m.id], m.folder_role === "trash")}
                className="flex h-6 w-6 items-center justify-center rounded text-fg-2 hover:bg-danger/10 hover:text-danger"
              >
                <Trash className="h-3.5 w-3.5" />
              </button>
            </div>
          </div>
        </div>
        <div className="flex items-center gap-1.5">
          {showAccount && m.account_label && (
            <span
              className="hidden max-w-28 shrink-0 truncate rounded bg-surface-2 px-1.5 py-px text-xs leading-4 text-fg-2 ring-1 ring-inset ring-line @max-[24rem]:inline-flex"
              title={m.account_email}
            >
              {m.account_label}
            </span>
          )}
          {m.has_attachments && <Paperclip className="h-3.5 w-3.5 shrink-0 text-fg-3" />}
          <span className={cn("min-w-0 truncate text-sm", m.unread ? "font-medium text-fg" : "text-fg-2")}>
            {m.subject || "(无主题)"}
          </span>
        </div>
        <div className="truncate text-[0.929rem] leading-5 text-fg-3">{m.snippet}</div>
      </div>
    </div>
  );
});

/** 本地草稿：点开接着写 */
function DraftList() {
  const { data, isPending } = useDrafts();
  const accounts = useAccounts();
  const openCompose = useUi((s) => s.openCompose);
  const pushToast = useUi((s) => s.pushToast);
  const queryClient = useQueryClient();
  const drafts = data ?? [];

  const discard = async (d: Draft) => {
    if (!d.id) return;
    try {
      await api.deleteDraft(d.id);
      await queryClient.invalidateQueries({ queryKey: ["drafts"] });
    } catch (e) {
      toastError(e);
      return;
    }
    pushToast({ kind: "info", text: "已删除草稿" });
  };

  if (isPending) {
    return (
      <div className="flex flex-1 items-center justify-center text-fg-3">
        <Spinner className="h-5 w-5" />
      </div>
    );
  }
  if (drafts.length === 0) {
    return <EmptyState icon={<FileText />} title="没有草稿" hint="写信写到一半关掉，会自动存到这里" />;
  }
  return (
    <div className="min-h-0 flex-1 overflow-y-auto">
      {[...drafts]
        .sort((a, b) => b.updated_at - a.updated_at)
        .map((d) => {
          const account = accounts.data?.find((a) => a.id === d.account_id);
          const to = d.to.map((a) => a.name || a.email).join("、") || "(未填写收件人)";
          return (
            <div
              key={d.id}
              onClick={() => openCompose({ draft: d })}
              className="group flex cursor-default items-center gap-3 border-b border-line/60 px-4 py-3 transition-colors hover:bg-surface-2/70"
            >
              <Avatar name={to} email={d.to[0]?.email ?? ""} size={36} />
              <div className="min-w-0 flex-1">
                <div className="flex items-center gap-2">
                  <span className="min-w-0 truncate text-sm font-medium">{d.subject || "(无主题)"}</span>
                  <span className="ml-auto shrink-0 text-xs text-fg-3">{fmtRelative(d.updated_at)}</span>
                </div>
                <div className="truncate text-[0.929rem] text-fg-2">
                  发给 {to}
                  {d.attachments.length > 0 && <span className="ml-2 text-fg-3">· {d.attachments.length} 个附件</span>}
                </div>
                <div className="truncate text-xs text-fg-3">{account?.label || d.account_id}</div>
              </div>
              <button
                type="button"
                title="删除草稿"
                aria-label="删除草稿"
                onClick={(e) => {
                  e.stopPropagation();
                  void discard(d);
                }}
                className="hidden rounded p-1.5 text-fg-3 hover:bg-danger/10 hover:text-danger group-hover:block"
              >
                <Trash className="h-4 w-4" />
              </button>
            </div>
          );
        })}
    </div>
  );
}
