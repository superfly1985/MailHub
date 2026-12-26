// 界面状态：当前看哪个文件夹、选中哪封邮件、写信窗口、提示条。服务端数据走 react-query，不放这里。

import { create } from "zustand";
import { openComposeWindow } from "./windows";
import type { Addr, Draft, DraftAttachment, FolderRole } from "./types";

/** 左侧栏选中的位置 */
export interface Selection {
  /** "all" = 所有账号；否则是账号 id */
  scope: "all" | string;
  /** 某个账号下的具体文件夹 */
  folderId?: number;
  /** 跨账号按角色聚合，比如"全部收件箱" */
  role?: FolderRole;
  /** 跨账号的星标邮件 */
  starred?: boolean;
  /** 本地草稿 */
  drafts?: boolean;
  title: string;
}

export type QuickFilter = "all" | "unread" | "starred" | "attachments";

export type SettingsTab = "general" | "accounts" | "mcp";

/** 打开写信窗口时带的内容 */
export interface ComposePrefill {
  /** 接着写已有草稿 */
  draft?: Draft;
  accountId?: string | null;
  to?: Addr[];
  cc?: Addr[];
  bcc?: Addr[];
  subject?: string;
  html?: string;
  inReplyTo?: string | null;
  references?: string[];
  attachments?: DraftAttachment[];
}

export interface Toast {
  id: number;
  kind: "info" | "success" | "error" | "warning";
  text: string;
  detail?: string;
  /** 附加动作，比如"打开文件夹" */
  action?: { label: string; run: () => void };
}

let toastSeq = 1;

interface UiState {
  page: "mail" | "contacts" | "stats";
  selection: Selection;
  query: string;
  filter: QuickFilter;
  limit: number;
  selectedId: number | null;
  settingsOpen: boolean;
  settingsTab: SettingsTab;
  /** 侧栏点版本号跳转更新区块的信号，自增一次跳一次 */
  updateSectionJump: number;
  toasts: Toast[];

  setPage: (page: "mail" | "contacts" | "stats") => void;
  setSelection: (s: Selection) => void;
  setQuery: (q: string) => void;
  setFilter: (f: QuickFilter) => void;
  loadMore: () => void;
  select: (id: number | null) => void;
  /** 打开写信（独立窗口）；写什么由 prefill 决定 */
  openCompose: (prefill?: ComposePrefill) => void;
  openSettings: (tab?: SettingsTab) => void;
  /** 打开设置 → 通用 → 滚到「更新」区块 */
  openUpdateSection: () => void;
  closeSettings: () => void;
  pushToast: (t: Omit<Toast, "id">, ttlMs?: number) => void;
  dismissToast: (id: number) => void;
}

export const INBOX_ALL: Selection = { scope: "all", role: "inbox", title: "全部收件箱" };

export const useUi = create<UiState>((set) => ({
  page: "mail",
  selection: INBOX_ALL,
  query: "",
  filter: "all",
  limit: 200,
  selectedId: null,
  settingsOpen: false,
  settingsTab: "general",
  updateSectionJump: 0,
  toasts: [],

  setPage: (page) => set({ page }),
  setSelection: (selection) => set({ selection, selectedId: null, query: "", filter: "all", limit: 200 }),
  setQuery: (query) => set({ query }),
  setFilter: (filter) => set({ filter }),
  loadMore: () => set((s) => ({ limit: s.limit + 200 })),
  select: (selectedId) => set({ selectedId }),
  // 写信永远在独立窗口：写一半切出去、切回来都不受主窗口影响
  openCompose: (prefill) => openComposeWindow(prefill),
  openSettings: (tab) => set({ settingsOpen: true, settingsTab: tab ?? "general" }),
  openUpdateSection: () => set((s) => ({ settingsOpen: true, settingsTab: "general", updateSectionJump: s.updateSectionJump + 1 })),
  closeSettings: () => set({ settingsOpen: false }),
  pushToast: (t, ttlMs = 4000) => {
    const id = toastSeq++;
    set((s) => ({ toasts: [...s.toasts.slice(-3), { ...t, id }] }));
    window.setTimeout(() => {
      set((s) => ({ toasts: s.toasts.filter((x) => x.id !== id) }));
    }, ttlMs);
  },
  dismissToast: (id) => set((s) => ({ toasts: s.toasts.filter((x) => x.id !== id) })),
}));

export function toastError(e: unknown) {
  const text = e instanceof Error ? e.message : String(e);
  useUi.getState().pushToast({ kind: "error", text: "操作失败", detail: text });
}
