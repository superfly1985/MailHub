// 左侧栏：写信、全部收件箱、各账号的文件夹、底部导航。

import {
  Archive,
  ChartColumn,
  ChevronDown,
  FileText,
  Folder,
  Inbox,
  PenLine,
  Settings,
  ShieldX,
  Star,
  Trash,
  Users,
} from "lucide-react";
import { Fragment, useEffect, useState, type ComponentType, type ReactNode } from "react";

import { cn } from "../lib/cn";
import { system } from "../lib/api";
import { folderDisplayName, fmtRelative } from "../lib/format";
import { loadPref, savePref } from "../lib/prefs";
import { useAccounts, useAllFolders, useDrafts } from "../lib/queries";
import { INBOX_ALL, type Selection, useUi } from "../lib/store";
import { useUpdate } from "../lib/updater";
import type { Folder as FolderT, FolderRole } from "../lib/types";
import { IconButton } from "./ui";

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
  return a.scope === b.scope && a.folderId === b.folderId && a.role === b.role && !!a.starred === !!b.starred && !!a.drafts === !!b.drafts;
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
  const selection = useUi((s) => s.selection);
  const setSelection = useUi((s) => s.setSelection);
  const page = useUi((s) => s.page);
  const setPage = useUi((s) => s.setPage);
  const openCompose = useUi((s) => s.openCompose);
  const openSettings = useUi((s) => s.openSettings);
  // 标题旁的版本号：有更新时带红点，点击直达设置里的更新区块
  const openUpdateSection = useUi((s) => s.openUpdateSection);
  const updateAvailable = useUpdate((s) => s.phase === "available");
  const [version, setVersion] = useState("");
  useEffect(() => {
    void system.info().then((i) => setVersion(i.version)).catch(() => {});
  }, []);
  // 每个账号的文件夹列表可以单独折叠，记住上次的取舍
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

        {single &&
          single.folders.map((f) => (
            <FolderItem key={f.id} folder={f} active={mailActive} alsoActive={f.role === "inbox"} selection={selection} setSelection={setSelection} />
          ))}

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

