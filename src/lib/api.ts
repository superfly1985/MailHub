// 界面和后端唯一的通道：Tauri 命令 `api` → mailhub-core 的路由（和本地 HTTP、MCP 同一套接口）。

import { invoke } from "@tauri-apps/api/core";
import type {
  Account,
  AccountInput,
  AccountTestResult,
  AccountView,
  AppInfo,
  AppSettings,
  Attachment,
  AttachmentPreview,
  Contact,
  ContactInput,
  ContactSyncReport,
  Draft,
  DraftAttachment,
  BackupContents,
  BatchResponse,
  Folder,
  LocalFolder,
  LocalFolderInput,
  LocalRule,
  LocalRuleInput,
  RuleApplyReport,
  McpConfig,
  MessageDetail,
  MessagePage,
  MsgFilter,
  MailGroup,
  MailGroupInput,
  OnlineRegisterResult,
  OnlineStatus,
  Preset,
  RestoreReport,
  SendRequest,
  SendResult,
  StatsReport,
  StorageInfo,
  SyncReport,
} from "./types";

/** 接口出错：kind 是错误类别（auth / offline / config / not_found ...），界面按类别提示 */
export class ApiError extends Error {
  kind: string;
  constructor(kind: string, message: string) {
    super(message);
    this.name = "ApiError";
    this.kind = kind;
  }
}

async function call<T>(method: "GET" | "POST" | "PATCH" | "DELETE", path: string, body?: unknown): Promise<T> {
  try {
    return await invoke<T>("api", { method, path, body });
  } catch (e) {
    if (e && typeof e === "object" && "message" in e) {
      const err = e as { kind?: string; message?: string };
      throw new ApiError(err.kind ?? "general", String(err.message ?? "操作失败"));
    }
    throw e instanceof Error ? e : new ApiError("general", String(e));
  }
}

type Params = Record<string, string | number | boolean | null | undefined>;

function qs(params: Params): string {
  const s = new URLSearchParams();
  for (const [k, v] of Object.entries(params)) {
    if (v !== undefined && v !== null && v !== "") s.set(k, String(v));
  }
  const str = s.toString();
  return str ? `?${str}` : "";
}

export const api = {
  // 账号
  accounts: () => call<AccountView[]>("GET", "accounts"),
  presets: () => call<Preset[]>("GET", "presets"),
  saveAccount: (input: AccountInput) => call<Account>("POST", "accounts", input),
  deleteAccount: (id: string) => call<{ ok: true }>("DELETE", `accounts/${id}`),
  setDefaultAccount: (id: string) => call<{ ok: true }>("POST", "accounts/default", { account_id: id }),
  testAccount: (input: AccountInput) => call<AccountTestResult>("POST", "accounts/test", input),

  // 文件夹与邮件
  folders: (accountId: string) => call<Folder[]>("GET", `folders${qs({ account_id: accountId })}`),
  messages: (f: MsgFilter) => call<MessagePage>("POST", "messages", f),
  message: (id: number) => call<MessageDetail>("GET", `messages/${id}`),
  setFlags: (ids: number[], flags: { unread?: boolean; starred?: boolean }) =>
    call<BatchResponse>("POST", "messages/flags", { ids, ...flags }),
  deleteMessages: (ids: number[], permanent = false) =>
    call<BatchResponse>("POST", "messages/delete", { ids, permanent }),
  moveMessages: (ids: number[], toFolderId: number) =>
    call<BatchResponse>("POST", "messages/move", { ids, to: toFolderId }),
  fetchFull: (id: number) => call<{ ok: true }>("POST", "messages/fetch_full", { id }),
  sync: (accountId?: string) => call<SyncReport[]>("POST", "sync", { account_id: accountId ?? null }),

  // 本地虚拟文件夹与规则（不改邮箱服务器）
  localFolders: () => call<LocalFolder[]>("GET", "local-folders"),
  saveLocalFolder: (f: LocalFolderInput) => call<LocalFolder>("POST", "local-folders", f),
  deleteLocalFolder: (id: number) => call<{ ok: true }>("DELETE", `local-folders/${id}`),
  rules: () => call<LocalRule[]>("GET", "rules"),
  saveRule: (r: LocalRuleInput) => call<LocalRule>("POST", "rules", r),
  deleteRule: (id: number) => call<{ ok: true }>("DELETE", `rules/${id}`),
  applyRules: (ruleId: number | null, preview: boolean) =>
    call<RuleApplyReport>("POST", "rules/apply", { rule_id: ruleId, preview }),
  setLocalFolders: (ids: number[], folderId: number, add: boolean) =>
    call<{ ok: true; affected: number }>("POST", "messages/local-folders", { ids, folder_id: folderId, add }),

  // 发送、草稿、附件
  send: (req: SendRequest) => call<SendResult>("POST", "send", req),
  drafts: (accountId?: string) => call<Draft[]>("GET", `drafts${qs({ account_id: accountId })}`),
  saveDraft: (d: Draft) => call<Draft>("POST", "drafts", d),
  deleteDraft: (id: number) => call<{ ok: true }>("DELETE", `drafts/${id}`),
  saveAttachment: (attachmentId: number, path?: string) =>
    call<{ path: string }>("POST", `attachments/${attachmentId}/save`, { path: path ?? null }),

  // 通讯录
  contacts: (params: { search?: string; source?: string } = {}) =>
    call<Contact[]>("GET", `contacts${qs(params)}`),
  saveContact: (c: ContactInput) => call<Contact>("POST", "contacts", c),
  deleteContact: (id: number) => call<{ ok: true }>("DELETE", `contacts/${id}`),
  promoteContact: (id: number) => call<{ ok: true }>("POST", "contacts/promote", { id }),
  setContactEnabled: (id: number, enabled: boolean) => call<{ ok: true }>("POST", "contacts/enabled", { id, enabled }),
  contactCounts: () => call<{ total: number; auto: number }>("GET", "contacts/counts"),
  suggest: (q: string, limit = 8) => call<Contact[]>("GET", `contacts/suggest${qs({ q, limit })}`),
  importContacts: (path?: string) =>
    call<ContactSyncReport>("POST", "contacts/import", { path: path ?? null }),
  exportContacts: (params: { path?: string; include_auto?: boolean } = {}) =>
    call<ContactSyncReport>("POST", "contacts/export", { include_auto: false, ...params }),

  // 邮件组（群发用，参与云端同步）
  groups: () => call<MailGroup[]>("GET", "groups"),
  saveGroup: (g: MailGroupInput) => call<MailGroup>("POST", "groups", g),
  deleteGroup: (id: string) => call<{ ok: true }>("DELETE", `groups/${id}`),

  // 统计、设置
  stats: (days: number, accountId?: string) =>
    call<StatsReport>("GET", `stats${qs({ days, account_id: accountId })}`),
  settings: () => call<AppSettings>("GET", "settings"),
  saveSettings: (s: AppSettings) => call<AppSettings>("POST", "settings", s),
  patchSettings: (patch: Partial<AppSettings>) => call<AppSettings>("PATCH", "settings", patch),

  // 存储位置、备份
  storageInfo: () => call<StorageInfo>("GET", "storage"),
  setStorageDir: (path: string, migrate: boolean) => call<{ ok: true }>("POST", "storage", { path, migrate }),
  exportBackup: (password: string, path: string) => call<BackupContents>("POST", "backup/export", { password, path }),
  importBackup: (path: string, password: string) => call<RestoreReport>("POST", "backup/import", { path, password }),

  // 云端账号（注册/登录后自动备份，多台电脑共用一个账号）
  onlineStatus: (ping = false) => call<OnlineStatus>("GET", `online${qs({ ping: ping ? 1 : undefined })}`),
  onlineRegister: (username: string, password: string, invite?: string) =>
    call<OnlineRegisterResult>("POST", "online/register", { username, password, invite }),
  onlineLogin: (username: string, password: string) => call<{ user_id: string; username: string }>("POST", "online/login", { username, password }),
  onlineLogout: () => call<{ ok: true }>("POST", "online/logout"),
  onlineUpload: () => call<{ version: number; size: number }>("POST", "online/upload"),
  onlineRestore: (password?: string) => call<RestoreReport>("POST", "online/restore", { password: password ?? null }),
  onlineChangePassword: (newPassword: string) => call<{ version: number }>("POST", "online/password", { new_password: newPassword }),
  onlineUnlink: (deleteCloud: boolean, password?: string) => call<{ ok: true }>("POST", "online/unlink", { delete_cloud: deleteCloud, password: password ?? null }),
};

// 不走接口的系统功能
export const system = {
  info: () => invoke<AppInfo>("app_info"),
  mcpConfig: () => invoke<McpConfig>("mcp_config"),
  openAttachment: (id: number) => invoke<string>("open_attachment", { id }),
  previewAttachment: (id: number) => invoke<AttachmentPreview>("preview_attachment", { id }),
  showInFolder: (path: string) => invoke<void>("show_in_folder", { path }),
  pickAttachments: () => invoke<DraftAttachment[]>("pick_attachments"),
  describeFiles: (paths: string[]) => invoke<DraftAttachment[]>("describe_files", { paths }),
  quit: () => invoke<void>("quit_app"),
  restart: () => invoke<void>("restart_app"),
};

export function warn(message: string | null | undefined) {
  return message ? new ApiError("warning", message) : null;
}

export type { Attachment };
