// 和 mailhub-core 的 model.rs 一一对应（serde 都是 snake_case）。

export type Security = "ssl" | "starttls" | "none";
export type TlsMode = "strict" | "compat" | "insecure";

export interface ServerConf {
  host: string;
  port: number;
  security: Security;
  /** 留空表示和登录邮箱相同 */
  username: string;
}

export interface Account {
  id: string;
  email: string;
  display_name: string;
  label: string;
  provider: string;
  imap: ServerConf;
  smtp: ServerConf;
  tls_mode: TlsMode;
  is_default: boolean;
  enabled: boolean;
  poll_interval_secs: number;
  idle_enabled: boolean;
  initial_sync_days: number;
  sort: number;
  created_at: number;
}

export type AccountState = "offline" | "connecting" | "syncing" | "idle" | "error";

export interface AccountStatus {
  state: AccountState;
  message: string | null;
  kind: string | null;
  last_sync: number | null;
  syncing_folder: string | null;
  new_messages: number;
}

export interface AccountView extends Account {
  status: AccountStatus;
  unread: number;
  has_password: boolean;
}

export interface AccountInput {
  id?: string | null;
  email?: string;
  display_name?: string;
  label?: string;
  provider?: string;
  auth_code?: string | null;
  smtp_auth_code?: string | null;
  imap?: ServerConf | null;
  smtp?: ServerConf | null;
  tls_mode?: TlsMode | null;
  is_default?: boolean | null;
  enabled?: boolean | null;
  poll_interval_secs?: number | null;
  idle_enabled?: boolean | null;
  initial_sync_days?: number | null;
}

export interface Preset {
  id: string;
  name: string;
  domains: string[];
  imap_host: string;
  imap_port: number;
  smtp_host: string;
  smtp_port: number;
  hint: string;
  always_send_id: boolean;
}

export interface AccountTestResult {
  imap: string | null;
  smtp: string | null;
  provider: string;
  hint: string | null;
}

export type FolderRole = "other" | "inbox" | "sent" | "drafts" | "trash" | "junk" | "archive";

export interface Folder {
  id: number;
  account_id: string;
  name: string;
  display_name: string;
  role: FolderRole;
  delimiter: string;
  total: number;
  unread: number;
}

export interface Addr {
  name: string;
  email: string;
}

export interface MessageSummary {
  id: number;
  account_id: string;
  folder_id: number;
  uid: number | null;
  message_id: string | null;
  subject: string;
  from_name: string;
  from_email: string;
  to: Addr[];
  cc: Addr[];
  /** Date 头的时间（秒） */
  date: number | null;
  size: number;
  unread: boolean;
  starred: boolean;
  draft: boolean;
  answered: boolean;
  forwarded: boolean;
  has_attachments: boolean;
  attachment_count: number;
  snippet: string;
  downloaded: boolean;
  account_email?: string;
  account_label?: string;
  /** 分类标签：收件=发件人的，已发送=第一个收件人的；对不上就没有 */
  sender_tag?: string;
  /** 发件人是本机自己的账号（自测件、账号互发），列表上显示「自己」片 */
  sender_is_self?: boolean;
  folder_name?: string;
  folder_role?: FolderRole;
}

export interface Attachment {
  id: number;
  message_id: number;
  idx: number;
  filename: string;
  content_type: string;
  size: number;
  content_id: string | null;
  inline: boolean;
}

export interface MessageDetail extends MessageSummary {
  bcc: Addr[];
  reply_to: Addr[];
  in_reply_to: string | null;
  references: string[];
  body_text: string;
  body_html: string;
  attachments: Attachment[];
  eml_available: boolean;
  headers: unknown;
}

export interface MsgFilter {
  account_id?: string | null;
  folder_id?: number | null;
  role?: FolderRole | null;
  query?: string | null;
  unread_only?: boolean;
  starred_only?: boolean;
  attachments_only?: boolean;
  local_folder_id?: number | null;
  limit?: number | null;
  offset?: number | null;
}

export interface MessagePage {
  messages: MessageSummary[];
  total: number;
}

export interface BatchFailure {
  ids: number[];
  error: string;
}

export interface BatchResponse {
  ok: true;
  warning: string | null;
  warnings: string[];
  affected: number;
  failures?: BatchFailure[];
}

export interface LocalFolder {
  id: number;
  name: string;
  parent_id: number | null;
  created_at: number;
  message_count: number;
}

export interface LocalFolderInput {
  id?: number | null;
  name: string;
  parent_id: number | null;
}

export interface RuleConditions {
  from: string;
  to: string;
  subject: string;
  keywords: string;
  has_attachments: boolean | null;
}

export interface LocalRule {
  id: number;
  name: string;
  enabled: boolean;
  sort: number;
  conditions: RuleConditions;
  folder_ids: number[];
  active_since: number;
  created_at: number;
  updated_at: number;
}

export interface LocalRuleInput {
  id?: number | null;
  name: string;
  enabled: boolean;
  conditions: RuleConditions;
  folder_ids: number[];
}

export interface RuleCount {
  rule_id: number;
  name: string;
  matched: number;
  added: number;
}

export interface RuleApplyReport {
  matched: number;
  added: number;
  rules: RuleCount[];
}

export interface AttachmentPreview {
  kind: "image" | "text";
  filename: string;
  mime: string;
  bytes_base64?: string;
  text?: string;
}

export interface Contact {
  id: number;
  name: string;
  email: string;
  note: string;
  group: string;
  /** manual = 手工添加；import = 导入；auto = 从邮件往来自动收集 */
  source: string;
  hit_count: number;
  first_seen: number;
  last_seen: number;
  /** 停用后写信联想（快速检索）不再带出，但来往统计照常 */
  enabled: boolean;
}

/** 邮件组（群发用的收件人集合），和联系人身上的标签是两回事；参与云端同步 */
export interface GroupMember {
  email: string;
  name: string;
}

export interface MailGroup {
  id: string;
  /** 全局唯一：跨设备合并按名字对上 */
  name: string;
  members: GroupMember[];
  created_at: number;
  updated_at: number;
}

export interface MailGroupInput {
  id: string | null;
  name: string;
  members: GroupMember[];
}

export interface ContactInput {
  id?: number | null;
  name?: string;
  email?: string;
  note?: string;
  group?: string;
}

export interface ContactSyncReport {
  path: string;
  total: number;
  imported: number;
  exported: number;
}

export interface DraftAttachment {
  path: string;
  name: string;
  size: number;
}

export interface Draft {
  id: number | null;
  account_id: string;
  to: Addr[];
  cc: Addr[];
  bcc: Addr[];
  subject: string;
  body_html: string;
  body_text: string;
  attachments: DraftAttachment[];
  in_reply_to: string | null;
  references: string[];
  updated_at: number;
}

export interface SendRequest {
  account_id?: string | null;
  to?: Addr[];
  cc?: Addr[];
  bcc?: Addr[];
  subject?: string;
  html?: string | null;
  text?: string | null;
  attachments?: DraftAttachment[];
  in_reply_to?: string | null;
  references?: string[];
  draft_id?: number | null;
}

export interface SendResult {
  message_id: string;
  sent_at: number;
  account_email: string;
  smtp_response: string | null;
  saved_to_sent: boolean;
  warning: string | null;
}

export interface SyncReport {
  account_id: string;
  ok: boolean;
  new_messages: number;
  elapsed_ms: number;
  error: string | null;
}

export interface AppSettings {
  minimize_to_tray: boolean;
  autostart: boolean;
  reading_pane: string;
  mark_read_on_open: boolean;
  mark_read_delay_ms: number;
  font_scale: string;
  theme: string;
  external_contacts_path: string;
  notifications: boolean;
}

export interface DayStat {
  date: string;
  received: number;
  sent: number;
}

export interface SenderStat {
  name: string;
  email: string;
  count: number;
  unread: number;
}

export interface StatsReport {
  days: number;
  from: number;
  to: number;
  received: number;
  sent: number;
  unread: number;
  unread_inbox: number;
  with_attachments: number;
  attachment_count: number;
  per_day: DayStat[];
  top_senders: SenderStat[];
  by_hour: number[];
  by_weekday: number[];
}

/** 核心库推过来的事件（model.rs 的 Event，带 type 标签） */
export type AppEvent =
  | { type: "account_status"; account_id: string; status: AccountStatus }
  | { type: "folders_changed"; account_id: string }
  | { type: "messages_changed"; account_id: string; folder_id: number }
  | { type: "new_messages"; account_id: string; messages: MessageSummary[] };

export interface AppInfo {
  version: string;
  data_dir: string;
  log_dir: string;
  port: number | null;
}

export interface McpConfig {
  mcpServers: { mailhub: { command: string; args: string[] } };
  port: number;
}

export interface StorageInfo {
  data_dir: string;
  default_dir: string;
  size_bytes: number;
  changeable: boolean;
}

export interface BackupContents {
  accounts: number;
  contacts: number;
  exported_at: number;
}

export interface RestoreReport {
  accounts: number;
  contacts_new: number;
  contacts_kept: number;
  groups_new: number;
  groups_kept: number;
}

/** 云端账号的状态（GET /api/online） */
export interface OnlineStatus {
  enabled: boolean;
  logged_in: boolean;
  server: string;
  username: string;
  user_id: string;
  registered_at: number;
  last_upload_at: number;
  last_version: number;
  last_bytes: number;
  last_error: string | null;
  fail_count: number;
  needs_relogin: boolean;
  has_password: boolean;
  // ping 时才有
  reachable?: boolean | null;
  invite_required?: boolean | null;
  server_info?: { ok?: boolean; version?: string; invite_required?: boolean; accounts?: number; bytes?: number; error?: string } | null;
  probe_error?: string | null;
}

/** 注册云端账号的响应 */
export interface OnlineRegisterResult {
  user_id: string;
  username: string;
  max_versions?: number;
  upload: { version?: number; size?: number; error?: string };
}
