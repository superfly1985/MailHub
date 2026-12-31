// 左侧栏：写信、全部收件箱、各账号的文件夹、底部导航。

import {
  Archive,
  ChartColumn,
  ChevronDown,
  FileText,
  Folder,
  FolderPlus,
  Inbox,
  Pencil,
  PenLine,
  Settings,
  ShieldX,
  Star,
  Trash,
  Users,
} from "lucide-react";
import { Fragment, useEffect, useState, type ComponentType, type ReactNode } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { ask } from "@tauri-apps/plugin-dialog";

import { cn } from "../lib/cn";
import { api, system } from "../lib/api";
import { folderDisplayName, fmtRelative } from "../lib/format";
import { loadPref, savePref } from "../lib/prefs";
import { useAccounts, useAllFolders, useDrafts, useLocalFolders } from "../lib/queries";
import { INBOX_ALL, toastError, type Selection, useUi } from "../lib/store";
import { useUpdate } from "../lib/updater";
import type { Folder as FolderT, FolderRole, LocalFolder } from "../lib/types";
import { Button, IconButton } from "./ui";
import { SettingsDialog, SettingsField, SettingsInput, SettingsSelect } from "./settings-ui";

export const STARRED_ALL: Selection = { scope: "all", starred: true, title: "星标邮件" };
export const DRAFTS_ALL: Selection = { scope: "all", drafts: true, title: "草稿箱" };

const ROLE_ICON: Record<FolderRole, ComponentType<{ className?: string }>> = {
  inbox: Inbox,
  sent: PenLine,
  drafts: FileText,
  trash: Trash,
  junk: ShieldX,
  archive: Archive,
  other: Folder,
};

function sameSelection(a: Selection, b: Selection) {
  return a.scope === b.scope && a.folderId === b.folderId && a.role === b.role && a.localFolderId === b.localFolderId && !!a.starred === !!b.starred && !!a.drafts === !!b.drafts;
}

function localFolderRows(folders: LocalFolder[]): { folder: LocalFolder; depth: number }[] {
  const children = new Map<number | null, LocalFolder[]>();
  for (const f of folders) {
    const key = f.parent_id;
    const list = children.get(key) ?? [];
    list.push(f);
    children.set(key, list);
  }
  const rows: { folder: LocalFolder; depth: number }[] = [];
  const visited = new Set<number>();
  const walk = (parent: number | null, depth: number) => {
    for (const f of children.get(parent) ?? []) {
      if (visited.has(f.id)) continue;
      visited.add(f.id);
      rows.push({ folder: f, depth });
      walk(f.id, depth + 1);
    }
  };
  walk(null, 0);
  // 防御异常孤儿数据：父级删掉但基础设施未级联时也别把它藏起来
  for (const f of folders) {
    if (!visited.has(f.id)) {
      visited.add(f.id);
      rows.push({ folder: f, depth: 0 });
      walk(f.id, 1);
    }
  }
  return rows;
}

function SideItem({
  icon: Icon,
  label,
  count,
  countMuted,
  active,
  indent,
  title,
  onClick,
}: {
  icon: ComponentType<{ className?: string }>;
  label: string;
  count?: number;
  countMuted?: boolean;
  active?: boolean;
  indent?: boolean;
  title?: string;
  onClick: () => void;
}) {
  return (
    <button
      type="button"
      title={title}
      onClick={onClick}
      className={cn(
        "group flex h-8 w-full items-center gap-2.5 rounded-md px-2.5 text-left text-sm transition-colors duration-100",
        indent && "pl-4",
        active ? "bg-accent-soft font-medium text-accent-fg" : "text-fg-2 hover:bg-surface-2 hover:text-fg",
      )}
    >
      <Icon className={cn("h-4 w-4 shrink-0", active ? "text-accent" : "text-fg-3 group-hover:text-fg-2")} />
      <span className="min-w-0 flex-1 truncate">{label}</span>
      {!!count && count > 0 && (
        <span className={cn("shrink-0 text-xs tabular-nums", countMuted ? "text-fg-3" : active ? "text-accent-fg" : "text-accent")}>
          {count > 999 ? "999+" : count}
        </span>
      )}
    </button>
  );
}

/** 账号名旁边的状态点：同步中转圈，出错变红，悬停看说明 */
function AccountStatusDot({ accountId }: { accountId: string }) {
  const accounts = useAccounts();
  const openSettings = useUi((s) => s.openSettings);
  const a = accounts.data?.find((x) => x.id === accountId);
  if (!a) return null;
  const { status } = a;
  const syncing = status.state === "connecting" || status.state === "syncing";
  const error = status.state === "error" || (!a.has_password && status.state === "offline");
  const tip = status.message
    ? status.message
    : syncing
      ? status.syncing_folder
        ? `正在同步 ${status.syncing_folder}`
        : "正在连接"
        : `上次同步：${fmtRelative(status.last_sync)}`;
  return (
    <button
      type="button"
      title={tip}
      aria-label={tip}
      onClick={() => openSettings("accounts")}
      className="flex h-5 w-5 items-center justify-center rounded text-fg-3 hover:bg-surface-2 hover:text-fg"
    >
      {syncing ? (
        <svg className="animate-spin-slow h-3.5 w-3.5 text-accent" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.5">
          <path d="M12 3a9 9 0 1 0 9 9" strokeLinecap="round" />
        </svg>
      ) : error ? (
        <span className="h-2 w-2 rounded-full bg-danger" />
      ) : (
        <span className="h-1.5 w-1.5 rounded-full bg-success" />
      )}
    </button>
  );
}

export function Sidebar() {
  const accounts = useAccounts();
  const groups = useAllFolders();
  const drafts = useDrafts();
  const localFolders = useLocalFolders();
  const selection = useUi((s) => s.selection);
  const setSelection = useUi((s) => s.setSelection);
  const page = useUi((s) => s.page);
  const setPage = useUi((s) => s.setPage);
  const openCompose = useUi((s) => s.openCompose);
  const openSettings = useUi((s) => s.openSettings);
  const pushToast = useUi((s) => s.pushToast);
  const qc = useQueryClient();
  const [folderDialog, setFolderDialog] = useState<{ id?: number; name: string; parent_id: number | null } | null>(null);
  const [folderBusy, setFolderBusy] = useState(false);
  const refreshLocal = async () => {
    await Promise.all([
      qc.invalidateQueries({ queryKey: ["local-folders"] }),
      qc.invalidateQueries({ queryKey: ["messages"] }),
    ]);
  };
  const saveFolder = async () => {
    if (!folderDialog || folderBusy) return;
    if (!folderDialog.name.trim()) {
      pushToast({ kind: "warning", text: "请填写文件夹名称" });
      return;
    }
    setFolderBusy(true);
    try {
      await api.saveLocalFolder({
        id: folderDialog.id ?? null,
        name: folderDialog.name.trim(),
        parent_id: folderDialog.parent_id,
      });
      setFolderDialog(null);
      await refreshLocal();
    } catch (e) {
      toastError(e);
    } finally {
      setFolderBusy(false);
    }
  };
  const removeFolder = async (f: LocalFolder) => {
    const all = localFolders.data ?? [];
    const affected = new Set<number>([f.id]);
    let grew = true;
    while (grew) {
      grew = false;
      for (const item of all) {
        if (item.parent_id !== null && affected.has(item.parent_id) && !affected.has(item.id)) {
          affected.add(item.id);
          grew = true;
        }
      }
    }
    const childCount = affected.size - 1;
    const scope = childCount > 0 ? `及其 ${childCount} 个子文件夹` : "";
    const yes = await ask(`删除本地文件夹“${f.name}”${scope}？夹里的邮件不会被删除，只移除本地归类。`, {
      title: "删除本地文件夹",
      kind: "warning",
      okLabel: "删除",
      cancelLabel: "取消",
    });
    if (!yes) return;
    try {
      await api.deleteLocalFolder(f.id);
      if (selection.localFolderId !== undefined && affected.has(selection.localFolderId)) {
        setSelection(INBOX_ALL);
        setPage("mail");
      }
      await refreshLocal();
    } catch (e) {
      toastError(e);
    }
  };
  // 标题旁的版本号：有更新时带红点，点击直达设置里的更新区块
  const openUpdateSection = useUi((s) => s.openUpdateSection);
  const updateAvailable = useUpdate((s) => s.phase === "available");
  const [version, setVersion] = useState("");
  useEffect(() => {
    void system.info().then((i) => setVersion(i.version)).catch(() => {});
  }, []);
  // 每个账号的文件夹列表可以单独折叠，只在本机记住上次的取舍
  const [collapsed, setCollapsed] = useState<Record<string, boolean>>(() => loadPref("collapsed-accounts", {}));
  const toggle = (id: string) =>
    setCollapsed((prev) => {
      const next = { ...prev, [id]: !prev[id] };
      savePref("collapsed-accounts", next);
      return next;
    });

  const list = accounts.data ?? [];
  const totalUnread = list.reduce((n, a) => n + a.unread, 0);
  const draftCount = drafts.data?.length ?? 0;
  // 只有一个账号时不重复列"全部收件箱"，直接显示它的文件夹
  const single = groups.length === 1 ? groups[0] : null;
  const mailActive = page === "mail";

  const goMail = (sel: Selection) => {
    setSelection(sel);
    setPage("mail");
  };

  const navItem = (active: boolean, label: string, icon: ReactNode, onClick: () => void) => (
    <button
      type="button"
      title={label}
      onClick={onClick}
      className={cn(
        // 宽度跟内容走、不用 flex-1 拉满：拉满的格子会把激活底色一直顶到文字边上
        "flex h-9 items-center gap-1.5 whitespace-nowrap rounded-md px-2 text-[0.929rem] transition-colors duration-100",
        active ? "bg-accent-soft font-medium text-accent-fg" : "text-fg-2 hover:bg-surface-2 hover:text-fg",
      )}
    >
      {icon}
      <span>{label}</span>
    </button>
  );

  return (
    <aside className="flex w-60 shrink-0 flex-col border-r border-line bg-bg">
      <div className="flex items-center gap-2.5 px-4 pb-1 pt-4">
        <Logo />
        <span className="text-[1.071rem] font-semibold tracking-tight">MailHub</span>
        <button
          type="button"
          onClick={() => openUpdateSection()}
          title={updateAvailable ? "有新版本，点击查看" : undefined}
          className="relative -ml-1 rounded px-1 py-0.5 text-xs text-fg-3 transition-colors hover:bg-surface-2 hover:text-fg-2"
        >
          {version ? `v${version}` : ""}
          {updateAvailable && <span className="absolute right-0 top-0.5 h-1.5 w-1.5 rounded-full bg-danger" />}
        </button>
        {/* 设置挪到标题旁：底栏三个带字的标签加齿轮挤不下，活性底色会贴住文字 */}
        <IconButton label="设置" onClick={() => openSettings("general")} className="ml-auto">
          <Settings className="h-4 w-4" />
        </IconButton>
      </div>

      <div className="px-3 pb-3 pt-3">
        <button
          type="button"
          onClick={() => openCompose()}
          className="flex h-9 w-full items-center justify-center gap-2 rounded-lg bg-accent text-sm font-medium text-white shadow-sm transition-colors hover:bg-accent-hover active:scale-[0.99]"
        >
          <PenLine className="h-4 w-4" />
          写信
        </button>
      </div>

      <nav className="min-h-0 flex-1 overflow-y-auto px-2 pb-2">
        {!single && (
          <div className="space-y-0.5">
            <SideItem icon={Inbox} label="全部收件箱" count={totalUnread} active={mailActive && sameSelection(selection, INBOX_ALL)} onClick={() => goMail(INBOX_ALL)} />
          </div>
        )}
        <div className="space-y-0.5">
          <SideItem
            icon={Star}
            label="星标邮件"
            active={mailActive && !!selection.starred}
            onClick={() => goMail(STARRED_ALL)}
          />
          <SideItem
            icon={FileText}
            label="草稿箱"
            count={draftCount}
            countMuted
            active={mailActive && !!selection.drafts}
            onClick={() => goMail(DRAFTS_ALL)}
          />
        </div>

        <div className="mt-4">
          <div className="mb-0.5 flex items-center justify-between px-2">
            <span className="px-0.5 text-xs font-semibold text-fg-2">本地文件夹</span>
            <button
              type="button"
              title="新建本地文件夹"
              aria-label="新建本地文件夹"
              onClick={() => setFolderDialog({ name: "", parent_id: null })}
              className="flex h-5 w-5 items-center justify-center rounded text-fg-3 transition-colors hover:bg-surface-2 hover:text-fg"
            >
              <FolderPlus className="h-3.5 w-3.5" />
            </button>
          </div>
          <div className="space-y-0.5">
            {localFolderRows(localFolders.data ?? []).map(({ folder, depth }) => {
              const active = mailActive && selection.localFolderId === folder.id;
              return (
                <div key={folder.id} className="group relative">
                  <button
                    type="button"
                    title={`${folder.name} · 共 ${folder.message_count} 封`}
                    onClick={() => goMail({ scope: "all", localFolderId: folder.id, title: folder.name })}
                    className={cn(
                      "flex h-8 w-full items-center gap-2.5 rounded-md px-2.5 text-left text-sm transition-colors duration-100",
                      active ? "bg-accent-soft font-medium text-accent-fg" : "text-fg-2 hover:bg-surface-2 hover:text-fg",
                    )}
                    style={{ paddingLeft: `${10 + depth * 14}px` }}
                  >
                    <Folder className={cn("h-4 w-4 shrink-0", active ? "text-accent" : "text-fg-3")} />
                    <span className="min-w-0 flex-1 truncate">{folder.name}</span>
                    {folder.message_count > 0 && (
                      <span className={cn("shrink-0 text-xs tabular-nums", active ? "text-accent-fg" : "text-fg-3")}>
                        {folder.message_count}
                      </span>
                    )}
                  </button>
                  <div className="absolute right-1 top-1/2 hidden -translate-y-1/2 items-center gap-0.5 rounded bg-bg/95 group-hover:flex">
                    <button
                      type="button"
                      title="编辑本地文件夹"
                      aria-label="编辑本地文件夹"
                      onClick={(e) => {
                        e.stopPropagation();
                        setFolderDialog({ id: folder.id, name: folder.name, parent_id: folder.parent_id });
                      }}
                      className="flex h-6 w-6 items-center justify-center rounded text-fg-3 hover:bg-surface-2 hover:text-fg"
                    >
                      <Pencil className="h-3.5 w-3.5" />
                    </button>
                    <button
                      type="button"
                      title="删除本地文件夹"
                      aria-label="删除本地文件夹"
                      onClick={(e) => {
                        e.stopPropagation();
                        void removeFolder(folder);
                      }}
                      className="flex h-6 w-6 items-center justify-center rounded text-fg-3 hover:bg-danger/10 hover:text-danger"
                    >
                      <Trash className="h-3.5 w-3.5" />
                    </button>
                  </div>
                </div>
              );
            })}
          </div>
        </div>

        {single && (
          <div className="mt-4">
            <div className="mb-0.5 px-2">
              <span className="px-0.5 text-xs font-semibold text-fg-2">邮箱文件夹</span>
            </div>
            <div className="space-y-0.5">
              {single.folders.map((f) => (
                <FolderItem key={f.id} folder={f} active={mailActive} alsoActive={f.role === "inbox"} selection={selection} setSelection={setSelection} />
              ))}
            </div>
          </div>
        )}

        {groups.length > 1 &&
          groups.map(({ account, folders }) => {
            const fold = !!collapsed[account.id];
            return (
              <div key={account.id} className="mt-4">
                <div className="mb-0.5 flex items-start gap-1 px-2">
                  <button
                    type="button"
                    title={fold ? "展开文件夹" : "折叠文件夹"}
                    aria-label={fold ? "展开文件夹" : "折叠文件夹"}
                    aria-expanded={!fold}
                    onClick={() => toggle(account.id)}
                    className="mt-1 flex h-5 w-5 shrink-0 items-center justify-center rounded text-fg-3 transition-colors hover:bg-surface-2 hover:text-fg"
                  >
                    <ChevronDown className={cn("h-3.5 w-3.5 transition-transform", fold && "-rotate-90")} />
                  </button>
                  <button
                    type="button"
                    onClick={() => goMail({ scope: account.id, role: "inbox", title: account.email })}
                    className="min-w-0 flex-1 pt-0.5 text-left"
                    title={`${account.label || account.email} 的收件箱`}
                  >
                    {/* 名字长了折两行显示全。不能开 break-all：它允许在任意字符断行，
                        有了它 wbr 形同虚设，域名照样被劈开。只在 @ 后给断行点，
                        overflow-wrap:anywhere 兜底超长的极端情况 */}
                    <span className="line-clamp-2 text-xs font-semibold leading-snug text-fg-2 [overflow-wrap:anywhere]">
                      {account.email.split(/(@)/).map((part, i) => (
                        <Fragment key={i}>
                          {part}
                          {part === "@" && <wbr />}
                        </Fragment>
                      ))}
                    </span>
                  </button>
                  {account.is_default && (
                    <span className="mt-1 shrink-0 rounded bg-accent-soft px-1 py-px text-[0.714rem] font-medium text-accent-fg">默认</span>
                  )}
                  <AccountStatusDot accountId={account.id} />
                </div>
                {!fold && (
                  <div className="space-y-0.5">
                    {folders.map((f) => (
                      <FolderItem key={f.id} folder={f} active={mailActive} alsoActive={false} selection={selection} setSelection={setSelection} />
                    ))}
                  </div>
                )}
              </div>
            );
          })}

        {accounts.isSuccess && list.length === 0 && (
          <button
            type="button"
            onClick={() => openSettings("accounts")}
            className="mt-4 w-full rounded-lg border border-dashed border-line px-3 py-3 text-center text-[0.929rem] leading-relaxed text-fg-2 transition-colors hover:border-accent hover:text-accent"
          >
            还没有添加邮箱
            <span className="mt-0.5 block text-xs text-fg-3">点击添加 163 / QQ / Foxmail / 新浪等</span>
          </button>
        )}
      </nav>

      <div className="flex items-center justify-center gap-1 border-t border-line px-3 py-2.5">
        {navItem(page === "mail", "邮件", <Inbox className="h-4 w-4" />, () => setPage("mail"))}
        {navItem(page === "contacts", "通讯录", <Users className="h-4 w-4" />, () => setPage("contacts"))}
        {navItem(page === "stats", "统计", <ChartColumn className="h-4 w-4" />, () => setPage("stats"))}
      </div>
      {folderDialog && (
        <SettingsDialog
          title={folderDialog.id ? "编辑本地文件夹" : "新建本地文件夹"}
          onClose={() => setFolderDialog(null)}
          onSubmit={() => void saveFolder()}
          footer={
            <>
              <Button size="lg" variant="ghost" onClick={() => setFolderDialog(null)}>
                取消
              </Button>
              <Button size="lg" variant="primary" type="submit" disabled={folderBusy}>
                {folderBusy ? "保存中…" : "保存"}
              </Button>
            </>
          }
        >
          <div className="space-y-4">
            <SettingsField id="local-folder-name" label="名称">
              <SettingsInput
                id="local-folder-name"
                value={folderDialog.name}
                onChange={(e) => setFolderDialog({ ...folderDialog, name: e.target.value })}
                autoFocus
                maxLength={80}
              />
            </SettingsField>
            <SettingsField id="local-folder-parent" label="上级文件夹">
              <SettingsSelect
                id="local-folder-parent"
                value={folderDialog.parent_id ?? ""}
                onChange={(e) =>
                  setFolderDialog({
                    ...folderDialog,
                    parent_id: e.target.value ? Number(e.target.value) : null,
                  })
                }
              >
                <option value="">（顶层）</option>
                {localFolderRows(localFolders.data ?? [])
                  .filter(({ folder }) => {
                    // 不能把上级设成自己或自己的后代，否则会形成环
                    if (folderDialog.id === undefined) return true;
                    const all = localFolders.data ?? [];
                    let cursor: number | null = folder.id;
                    while (cursor !== null) {
                      if (cursor === folderDialog.id) return false;
                      cursor = all.find((f) => f.id === cursor)?.parent_id ?? null;
                    }
                    return true;
                  })
                  .map(({ folder, depth }) => (
                    <option key={folder.id} value={folder.id}>
                      {"　".repeat(depth)}
                      {folder.name}
                    </option>
                  ))}
              </SettingsSelect>
            </SettingsField>
            <p className="text-[0.857rem] leading-[1.55] text-fg-2">本地文件夹只在 MailHub 内归类邮件，不改变邮箱服务器上的文件夹或邮件位置。</p>
          </div>
        </SettingsDialog>
      )}
    </aside>
  );
}

function FolderItem({
  folder,
  active,
  alsoActive,
  selection,
  setSelection,
}: {
  folder: FolderT;
  active: boolean;
  /** 选中的是"全部收件箱"而侧栏没单列这一项（只有一个账号）时，它就等于这个收件箱 */
  alsoActive: boolean;
  selection: Selection;
  setSelection: (s: Selection) => void;
}) {
  const setPage = useUi((s) => s.setPage);
  const icon = ROLE_ICON[folder.role] ?? Folder;
  const sel: Selection = { scope: folder.account_id, folderId: folder.id, title: folderDisplayName(folder) };
  return (
    <SideItem
      icon={icon}
      label={folderDisplayName(folder)}
      count={folder.unread}
      countMuted={folder.role !== "inbox"}
      active={active && (sameSelection(selection, sel) || (alsoActive && sameSelection(selection, INBOX_ALL)))}
      indent
      title={`${folderDisplayName(folder)} · 共 ${folder.total} 封`}
      onClick={() => {
        // 在通讯录/统计页点侧栏也要能跳回邮件
        setSelection(sel);
        setPage("mail");
      }}
    />
  );
}

function Logo() {
  return (
    <svg viewBox="0 0 32 32" className="h-7 w-7" aria-hidden>
      <rect width="32" height="32" rx="8" fill="var(--accent)" />
      <path
        d="M8.5 11.5h15v9.5a1 1 0 0 1-1 1h-13a1 1 0 0 1-1-1v-9.5Z"
        fill="#fff"
        fillOpacity="0.18"
        stroke="#fff"
        strokeWidth="1.8"
        strokeLinejoin="round"
      />
      <path d="M9 12.2 16 18l7-5.8" fill="none" stroke="#fff" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}

