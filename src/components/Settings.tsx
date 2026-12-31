// 设置窗口：通用、邮箱账号、收信规则、云端与备份、更新与数据、MCP 接入。
// 内容按窄窗口设计：通用页单列卡片，横向尽量少堆控件，窗口变窄时设置行自动上下排。

import { useQueryClient } from "@tanstack/react-query";
import { ask, open, save } from "@tauri-apps/plugin-dialog";
import { type Update } from "@tauri-apps/plugin-updater";
import {
  Archive,
  ArchiveRestore,
  CircleCheck,
  Cloud,
  CloudDownload,
  CloudOff,
  Database,
  FolderInput,
  FolderOpen,
  FolderPlus,
  ListFilter,
  LogIn,
  Mail,
  MoreHorizontal,
  Pencil,
  Plus,
  Plug,
  RefreshCw,
  ShieldCheck,
  SlidersHorizontal,
  Trash,
  TriangleAlert,
  UserPlus,
  X,
} from "lucide-react";
import { useEffect, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";

import { CloudLoginModal, CloudRegisterModal } from "./CloudAuth";
import { ContextMenu, type MenuItem } from "./ContextMenu";
import { AccountForm } from "./AccountForm";
import { Avatar } from "./Avatar";
import { RulesTab } from "./RulesTab";
import {
  PasswordInput,
  Pill,
  Segmented,
  SettingCard,
  SettingRow,
  SettingsDialog,
  SettingsField,
  SettingsIconButton,
  SettingsInput,
  SettingsSelect,
} from "./settings-ui";
import { Button, CopyBox, Spinner, Toggle } from "./ui";
import { api, system } from "../lib/api";
import { cn } from "../lib/cn";
import { fmtRelative } from "../lib/format";
import { useAccounts, usePresets, useSettings } from "../lib/queries";
import { useUpdate } from "../lib/updater";
import { toastError, useUi, type SettingsTab } from "../lib/store";
import type { Account, AppInfo, AppSettings, McpConfig, OnlineStatus, StorageInfo } from "../lib/types";

const TABS: {
  key: SettingsTab;
  label: string;
  icon: ReactNode;
  title: string;
  sub: string;
}[] = [
  {
    key: "general",
    label: "通用",
    icon: <SlidersHorizontal className="h-4 w-4" />,
    title: "通用",
    sub: "外观、阅读与日常行为",
  },
  {
    key: "accounts",
    label: "邮箱账号",
    icon: <Mail className="h-4 w-4" />,
    title: "邮箱账号",
    sub: "管理发件身份与收件连接，支持常用邮箱和任意 IMAP 邮箱",
  },
  {
    key: "rules",
    label: "收信规则",
    icon: <ListFilter className="h-4 w-4" />,
    title: "收信规则",
    sub: "新邮件同步进 MailHub 时自动归类到本地文件夹，不改动服务器上的邮件",
  },
  {
    key: "cloud",
    label: "云端与备份",
    icon: <Cloud className="h-4 w-4" />,
    title: "云端与备份",
    sub: "零知识加密同步，以及本地数据备份",
  },
  {
    key: "update",
    label: "更新与数据",
    icon: <Database className="h-4 w-4" />,
    title: "更新与数据",
    sub: "软件更新、数据目录与日志",
  },
  {
    key: "mcp",
    label: "MCP 接入",
    icon: <Plug className="h-4 w-4" />,
    title: "MCP 接入",
    sub: "让 AI 助手通过本机 MCP 服务使用 MailHub 收发与管理邮件",
  },
];

export function SettingsModal() {
  const open = useUi((s) => s.settingsOpen);
  const tab = useUi((s) => s.settingsTab);
  const openSettings = useUi((s) => s.openSettings);
  const closeSettings = useUi((s) => s.closeSettings);
  const qc = useQueryClient();
  const pushToast = useUi((s) => s.pushToast);
  const { data: savedSettings } = useSettings();
  const [form, setForm] = useState<AppSettings | null>(null);
  const [baseline, setBaseline] = useState<AppSettings | null>(null);
  const [saving, setSaving] = useState(false);
  const [version, setVersion] = useState("");
  const sheetRef = useRef<HTMLDivElement>(null);
  const scrollRef = useRef<HTMLDivElement>(null);
  const closeRef = useRef<() => void>(() => {});
  const confirmingRef = useRef(false);

  // 和打开弹窗时的基线比：保存时只提交改过的字段，别处同时改的设置不会被这份表单盖掉
  const dirty = !!form && !!baseline && JSON.stringify(form) !== JSON.stringify(baseline);
  const activeTab = TABS.find((t) => t.key === tab) ?? TABS[0];

  useEffect(() => {
    if (open) {
      setForm(savedSettings ?? null);
      setBaseline(savedSettings ?? null);
      setSaving(false);
      void system.info().then((i) => setVersion(i.version)).catch(() => {});
    } else {
      setForm(null);
      setBaseline(null);
      setSaving(false);
    }
    // 只在打开 / 关闭时同步一次表单，避免后台查询更新覆盖正在编辑的内容
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open]);

  useEffect(() => {
    if (open && savedSettings && form === null) {
      setForm(savedSettings);
      setBaseline(savedSettings);
    }
  }, [open, savedSettings, form]);

  const confirmDiscard = async (): Promise<boolean> => {
    if (!dirty) return true;
    if (confirmingRef.current) return false;
    confirmingRef.current = true;
    try {
      return await ask("有未保存的设置更改，继续操作会丢失这些更改。", {
        title: "放弃未保存的更改？",
        kind: "warning",
        okLabel: "放弃更改",
        cancelLabel: "继续编辑",
      });
    } catch {
      return false;
    } finally {
      confirmingRef.current = false;
    }
  };

  const requestClose = async () => {
    if (tab === "general" && dirty) {
      if (!(await confirmDiscard())) return;
      setForm(savedSettings ?? null);
      setBaseline(savedSettings ?? null);
    }
    closeSettings();
  };
  closeRef.current = () => void requestClose();

  const changeTab = async (next: SettingsTab) => {
    if (next === tab) return;
    if (tab === "general" && dirty) {
      if (!(await confirmDiscard())) return;
      setForm(savedSettings ?? null);
      setBaseline(savedSettings ?? null);
    }
    openSettings(next);
  };

  const save = async () => {
    if (!form || saving) return;
    setSaving(true);
    try {
      const patch: Partial<AppSettings> = {};
      if (baseline) {
        for (const key of Object.keys(form) as Array<keyof AppSettings>) {
          if (form[key] !== baseline[key]) {
            (patch as Record<string, AppSettings[keyof AppSettings]>)[key] = form[key];
          }
        }
      }
      const saved = Object.keys(patch).length ? await api.patchSettings(patch) : await api.settings();
      qc.setQueryData(["settings"], saved);
      setForm(saved);
      setBaseline(saved);
      pushToast({ kind: "success", text: "设置已保存" });
    } catch (e) {
      toastError(e);
    } finally {
      setSaving(false);
    }
  };

  useEffect(() => {
    if (!open) return;
    const previous = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    const onKey = (e: KeyboardEvent) => {
      if (e.isComposing) return;
      // 子弹窗（登录框、备份、规则编辑等）自己处理键盘；这里不再重复响应 Esc / Tab
      if (document.querySelectorAll('[role="dialog"][aria-modal="true"]').length > 1) return;
      if (e.key === "Escape") {
        e.preventDefault();
        closeRef.current();
        return;
      }
      if (e.key !== "Tab") return;
      const root = sheetRef.current;
      if (!root) return;
      const focusable = Array.from(
        root.querySelectorAll<HTMLElement>(
          'button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), a[href], [tabindex]:not([tabindex="-1"])',
        ),
      ).filter((el) => el.getClientRects().length > 0);
      if (focusable.length === 0) return;
      const first = focusable[0];
      const last = focusable[focusable.length - 1];
      if (e.shiftKey && document.activeElement === first) {
        e.preventDefault();
        last.focus();
      } else if (!e.shiftKey && document.activeElement === last) {
        e.preventDefault();
        first.focus();
      }
    };
    window.addEventListener("keydown", onKey);
    const focusTimer = window.setTimeout(() => sheetRef.current?.focus(), 0);
    return () => {
      window.clearTimeout(focusTimer);
      window.removeEventListener("keydown", onKey);
      previous?.focus();
    };
  }, [open]);

  useEffect(() => {
    if (scrollRef.current) scrollRef.current.scrollTop = 0;
  }, [tab]);

  if (!open) return null;

  const setField = <K extends keyof AppSettings>(key: K, value: AppSettings[K]) => {
    setForm((prev) => (prev ? { ...prev, [key]: value } : prev));
  };

  return createPortal(
    <div
      className="animate-rise fixed inset-0 z-50 flex items-center justify-center bg-black/45 p-4 max-[620px]:p-2"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) closeRef.current();
      }}
    >
      <div
        ref={sheetRef}
        role="dialog"
        aria-modal="true"
        aria-label="设置"
        tabIndex={-1}
        className="animate-pop flex h-[min(86vh,46rem)] max-h-[calc(100vh_-_2rem)] w-[min(54rem,calc(100vw_-_2rem))] flex-col overflow-hidden rounded-[1.143rem] border border-line bg-surface text-fg shadow-[0_28px_72px_rgba(10,15,30,0.34),0_4px_14px_rgba(10,15,30,0.16)] outline-none max-[620px]:h-[calc(100vh_-_1rem)] max-[620px]:max-h-none max-[620px]:w-[calc(100vw_-_1rem)] dark:shadow-[0_28px_72px_rgba(0,0,0,0.52),0_4px_14px_rgba(0,0,0,0.35)]"
      >
        <div className="flex min-h-0 flex-1 max-[620px]:flex-col">
          <aside className="flex w-[11.5rem] shrink-0 flex-col border-r border-line bg-bg max-[620px]:w-full max-[620px]:flex-row max-[620px]:items-center max-[620px]:border-b max-[620px]:border-r-0 max-[620px]:p-1.5">
            <div className="flex h-[5.286rem] shrink-0 items-center gap-2 px-3 text-[1.071rem] font-semibold tracking-[0.2px] max-[620px]:hidden">
              <SlidersHorizontal className="h-[1.143rem] w-[1.143rem] text-fg-2" />
              设置
            </div>
            <nav
              aria-label="设置分类"
              className="flex flex-col gap-0.5 px-2 max-[620px]:min-w-0 max-[620px]:flex-1 max-[620px]:flex-row max-[620px]:overflow-x-auto max-[620px]:px-0"
            >
              {TABS.map((t) => (
                <button
                  key={t.key}
                  type="button"
                  aria-current={tab === t.key ? "page" : undefined}
                  onClick={() => void changeTab(t.key)}
                  className={cn(
                    "flex h-[2.714rem] w-full items-center gap-2 whitespace-nowrap rounded-[0.643rem] px-2.5 text-left text-[0.929rem] transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent/45 max-[620px]:h-[2.429rem] max-[620px]:w-auto max-[620px]:shrink-0 max-[620px]:gap-1.5 max-[620px]:px-2",
                    tab === t.key
                      ? "bg-accent-soft font-semibold text-accent-fg"
                      : "text-fg-2 hover:bg-surface hover:text-fg",
                  )}
                >
                  {t.icon}
                  {t.label}
                </button>
              ))}
            </nav>
            <div className="mt-auto px-2.5 pb-1 pt-3 text-[0.857rem] text-fg-2 max-[620px]:hidden">
              MailHub {version ? `v${version}` : ""}
            </div>
          </aside>

          <main className="flex min-h-0 min-w-0 flex-1 flex-col bg-surface">
            <div className="relative shrink-0 px-5 pb-3 pt-5">
              <button
                type="button"
                aria-label="关闭设置"
                title="关闭"
                onClick={() => closeRef.current()}
                className="absolute right-3 top-3 flex h-9 w-9 items-center justify-center rounded-[0.643rem] text-fg-3 transition-colors hover:bg-surface-2 hover:text-fg focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent/45"
              >
                <X className="h-4 w-4" />
              </button>
              <h1 className="pr-10 text-[1.429rem] font-semibold leading-[1.3] tracking-[0.1px] text-fg">{activeTab.title}</h1>
              <p className="mt-1 pr-10 text-[0.929rem] leading-[1.5] text-fg-2">{activeTab.sub}</p>
            </div>

            <div ref={scrollRef} className="min-h-0 flex-1 overflow-y-auto">
              {tab === "general" &&
                (form ? (
                  <GeneralTab form={form} setField={setField} />
                ) : (
                  <div className="px-5 py-10 text-center text-[0.929rem] text-fg-2">正在读取设置…</div>
                ))}
              {tab === "accounts" && <AccountsTab />}
              {tab === "rules" && <RulesTab />}
              {tab === "cloud" && <CloudTab />}
              {tab === "update" && <UpdateDataTab />}
              {tab === "mcp" && <McpTab />}
            </div>

            {tab === "general" && form && (
              <div className="flex shrink-0 flex-wrap items-center justify-between gap-2 border-t border-line bg-surface px-5 py-3">
                <div className="flex items-center gap-1.5 text-[0.929rem] text-fg-2">
                  {dirty ? (
                    <>
                      <TriangleAlert className="h-4 w-4 text-warning" />
                      <span>有未保存的更改</span>
                    </>
                  ) : (
                    <>
                      <CircleCheck className="h-4 w-4 text-success" />
                      <span>所有更改已保存</span>
                    </>
                  )}
                </div>
                <Button variant="primary" size="lg" disabled={!dirty || saving} onClick={() => void save()}>
                  {saving && <Spinner className="h-4 w-4" />}
                  {saving ? "保存中…" : "保存更改"}
                </Button>
              </div>
            )}
          </main>
        </div>
      </div>
    </div>,
    document.body,
  );
}

// ---------- 通用 ----------

function GeneralTab({
  form,
  setField,
}: {
  form: AppSettings;
  setField: <K extends keyof AppSettings>(key: K, value: AppSettings[K]) => void;
}) {
  return (
    <div className="space-y-3 px-5 pb-7">
      <SettingCard title="外观">
        <SettingRow label="主题" description="跟随系统时随 Windows 亮暗色自动切换">
          <Segmented
            label="主题"
            value={form.theme}
            onChange={(v) => setField("theme", v)}
            options={[
              { value: "system", label: "跟随系统" },
              { value: "light", label: "浅色" },
              { value: "dark", label: "深色" },
            ]}
          />
        </SettingRow>
        <SettingRow label="字号" description="调整整个界面的基准字号">
          <Segmented
            label="字号"
            value={form.font_scale}
            onChange={(v) => setField("font_scale", v)}
            options={[
              { value: "small", label: "紧凑" },
              { value: "normal", label: "标准" },
              { value: "large", label: "偏大" },
            ]}
          />
        </SettingRow>
      </SettingCard>

      <SettingCard title="阅读">
        <SettingRow label="阅读窗格" description="选中邮件时，在右侧直接显示内容">
          <Segmented
            label="阅读窗格"
            value={form.reading_pane}
            onChange={(v) => setField("reading_pane", v)}
            options={[
              { value: "right", label: "右侧显示" },
              { value: "off", label: "不显示" },
            ]}
          />
        </SettingRow>
        <SettingRow label="打开邮件后标为已读" description="只对真正打开过的邮件生效">
          <Toggle
            checked={form.mark_read_on_open}
            onChange={(v) => setField("mark_read_on_open", v)}
            ariaLabel="打开邮件后标为已读"
          />
        </SettingRow>
        {form.mark_read_on_open && (
          <SettingRow label="已读延迟" description="打开后停留多久再标记，避免快速划过就消失">
            <SettingsSelect
              aria-label="已读延迟"
              value={String(form.mark_read_delay_ms)}
              onChange={(e) => setField("mark_read_delay_ms", Number(e.target.value))}
              className="w-full @min-[23rem]:w-[8.5rem]"
            >
              <option value="0">立即</option>
              <option value="800">稍等 1 秒</option>
              <option value="3000">3 秒</option>
            </SettingsSelect>
          </SettingRow>
        )}
        <SettingRow label="系统通知" description="收到新邮件时弹出系统提醒">
          <Toggle
            checked={form.notifications}
            onChange={(v) => setField("notifications", v)}
            ariaLabel="有新邮件时弹出系统通知"
          />
        </SettingRow>
      </SettingCard>

      <SettingCard title="行为">
        <SettingRow label="关闭窗口时收进托盘" description="不退出程序，继续在后台收信">
          <Toggle
            checked={form.minimize_to_tray}
            onChange={(v) => setField("minimize_to_tray", v)}
            ariaLabel="关闭窗口时收进托盘"
          />
        </SettingRow>
        <SettingRow label="开机自动启动" description="登录 Windows 后在托盘里安静运行">
          <Toggle checked={form.autostart} onChange={(v) => setField("autostart", v)} ariaLabel="开机自动启动" />
        </SettingRow>
      </SettingCard>

      <SettingCard title="通讯录">
        <div className="px-4 py-3.5">
          <label htmlFor="settings-contacts-path" className="block text-[0.929rem] font-medium leading-snug text-fg">
            外部通讯录文件
          </label>
          <div className="mt-2">
            <SettingsInput
              id="settings-contacts-path"
              value={form.external_contacts_path}
              onChange={(e) => setField("external_contacts_path", e.target.value)}
              placeholder="~/.zcode/mail-contacts/contacts.json"
            />
          </div>
          <div className="mt-1.5 text-[0.857rem] leading-[1.55] text-fg-2">
            和其它工具共用的通讯录文件；通讯录页的「导入 / 导出」读写的就是它，留空则用默认位置。
          </div>
        </div>
      </SettingCard>
    </div>
  );
}

// ---------- 云端与备份 ----------

function CloudTab() {
  return (
    <div className="space-y-3 px-5 pb-7">
      <CloudAccountSection />
      <BackupSection />
    </div>
  );
}

// ---------- 更新与数据 ----------

function UpdateDataTab() {
  return (
    <div className="space-y-3 px-5 pb-7">
      <UpdateSection />
      <DataInfo />
    </div>
  );
}

function fmtBytes(n: number): string {
  if (n < 1024 * 1024) return `${Math.max(1, Math.round(n / 1024))} KB`;
  if (n < 1024 * 1024 * 1024) return `${(n / 1024 / 1024).toFixed(1)} MB`;
  return `${(n / 1024 / 1024 / 1024).toFixed(2)} GB`;
}

function DataInfo() {
  const [info, setInfo] = useState<AppInfo | null>(null);
  const [storage, setStorage] = useState<StorageInfo | null>(null);
  const [picked, setPicked] = useState<string | null>(null);
  useEffect(() => {
    void system.info().then(setInfo).catch(() => {});
    void api.storageInfo().then(setStorage).catch(() => {});
  }, []);

  const pickDir = async () => {
    try {
      const dir = await open({ directory: true, multiple: false, title: "选择新的存储目录" });
      if (typeof dir === "string") setPicked(dir);
    } catch (e) {
      toastError(e);
    }
  };

  return (
    <>
      <SettingCard title="数据与日志">
        <SettingRow
          label="数据目录"
          description={
            <span className="select-text break-all">
              {storage?.data_dir ?? info?.data_dir ?? "…"}
              {storage && ` · 共 ${fmtBytes(storage.size_bytes)}`}
            </span>
          }
        >
          {storage?.changeable && (
            <Button size="lg" onClick={() => void pickDir()}>
              <FolderInput className="h-4 w-4" />
              更改位置
            </Button>
          )}
        </SettingRow>
        <SettingRow label="运行日志" description="出问题时看这里，日志保留最近 7 天">
          <Button size="lg" onClick={() => system.showInFolder(info?.log_dir ?? "").catch(toastError)}>
            <FolderOpen className="h-4 w-4" />
            打开日志目录
          </Button>
        </SettingRow>
      </SettingCard>
      {picked && <MigrateModal dir={picked} sizeBytes={storage?.size_bytes ?? 0} onClose={() => setPicked(null)} />}
    </>
  );
}

// ---------- 更新 ----------
// 检查状态放在 src/lib/updater.ts 全局共享：侧栏版本号的红点也读它

function fmtMB(n: number): string {
  return `${(n / 1024 / 1024).toFixed(1)} MB`;
}

function UpdateSection() {
  const phase = useUpdate((s) => s.phase);
  const update = useUpdate((s) => s.update);
  const error = useUpdate((s) => s.error);
  const runCheck = useUpdate((s) => s.runCheck);
  const pushToast = useUi((s) => s.pushToast);
  const [version, setVersion] = useState("");
  useEffect(() => {
    void system.info().then((i) => setVersion(i.version)).catch(() => {});
  }, []);
  const [install, setInstall] = useState<null | { got: number; total: number | null } | "done">(null);
  const [dismissed, setDismissed] = useState(false);

  const startInstall = async (u: Update) => {
    setInstall({ got: 0, total: null });
    try {
      await u.downloadAndInstall((event) => {
        switch (event.event) {
          case "Started":
            setInstall({ got: 0, total: event.data.contentLength ?? null });
            break;
          case "Progress":
            // setState 的函数形态：同一个事件风暴里拿到的 got 永远是最新值
            setInstall((s) => (s && s !== "done" ? { got: s.got + event.data.chunkLength, total: s.total } : s));
            break;
          case "Finished":
            break;
        }
      });
      setInstall("done");
    } catch (e) {
      setInstall(null);
      toastError(e);
    }
  };

  const restart = () => {
    void system.restart().catch((e) => {
      pushToast({ kind: "error", text: "重启失败，请手动重启" });
      toastError(e);
    });
  };

  const latest = phase === "latest";
  const available = phase === "available" && !!update && !dismissed;
  const pill =
    latest ? (
      <Pill tone="success" dot>
        已是最新版本
      </Pill>
    ) : phase === "available" && update ? (
      <Pill tone="accent">有新版本</Pill>
    ) : phase === "checking" ? (
      <Pill>正在检查</Pill>
    ) : phase === "error" ? (
      <Pill tone="danger">检查失败</Pill>
    ) : null;

  return (
    <SettingCard id="update-section" title="软件更新" action={pill}>
      <div className="border-t border-line/70 px-4 py-3.5">
        <div className="flex flex-col gap-2.5 @min-[23rem]:flex-row @min-[23rem]:items-center @min-[23rem]:justify-between">
          <div className="min-w-0">
            <div className="text-[0.929rem] font-medium text-fg">
              {version ? `当前版本 v${version}` : "当前版本"}
              {available && update && ` → 新版本 v${update.version}`}
            </div>
            <div className="mt-0.5 text-[0.857rem] leading-[1.55] text-fg-2">
              {phase === "never" || (phase === "available" && dismissed)
                ? "启动时会自动检查一次；不自动下载，装不装由你决定"
                : phase === "checking"
                  ? "正在检查更新…"
                  : phase === "error"
                    ? error || "检查更新失败"
                    : latest
                      ? "安装包会从更新服务器下载并校验签名"
                      : available
                        ? "下载完成后会提示重启安装，安装包会校验签名"
                        : ""}
            </div>
          </div>
          <div className="flex flex-wrap items-center gap-1.5">
            {(phase === "never" || (phase === "available" && dismissed)) && (
              <Button
                size="lg"
                onClick={() => {
                  setDismissed(false);
                  void runCheck();
                }}
              >
                <RefreshCw className="h-4 w-4" />
                检查更新
              </Button>
            )}
            {phase === "checking" && (
              <span className="flex items-center gap-2 text-[0.929rem] text-fg-2">
                <RefreshCw className="h-4 w-4 animate-spin" />
                检查中…
              </span>
            )}
            {latest && (
              <Button size="lg" variant="ghost" onClick={() => void runCheck()}>
                再查一次
              </Button>
            )}
            {phase === "error" && (
              <Button size="lg" onClick={() => void runCheck()}>
                重试
              </Button>
            )}
          </div>
        </div>

        {phase === "available" && update && !dismissed && (
          <div className="mt-3 space-y-2.5 border-t border-line/70 pt-3">
            {update.body && (
              <div className="max-h-32 overflow-y-auto rounded-[0.643rem] bg-surface-2/70 px-3 py-2 text-[0.857rem] leading-[1.6] text-fg-2">
                <div className="mb-1 font-medium text-fg">v{update.version} 更新内容</div>
                <div className="whitespace-pre-wrap">{update.body}</div>
              </div>
            )}
            {install === "done" ? (
              <div className="flex flex-wrap items-center gap-2">
                <span className="text-[0.929rem] text-fg-2">安装完成，重启后生效</span>
                <Button size="lg" variant="primary" onClick={restart}>
                  立即重启
                </Button>
              </div>
            ) : install ? (
              <div className="space-y-1.5">
                <div className="flex flex-wrap items-center justify-between gap-2 text-[0.857rem] text-fg-2">
                  <span>
                    正在下载安装… {fmtMB(install.got)}
                    {install.total != null && ` / ${fmtMB(install.total)}`}
                  </span>
                  <span>装好后会提示重启</span>
                </div>
                <div className="h-1.5 overflow-hidden rounded-full bg-surface-2">
                  <div
                    className={cn("h-full rounded-full bg-accent transition-[width]", install.total == null && "w-1/3")}
                    style={
                      install.total != null
                        ? { width: `${Math.min(100, Math.round((install.got / install.total) * 100))}%` }
                        : undefined
                    }
                  />
                </div>
              </div>
            ) : (
              <div className="flex flex-wrap items-center gap-1.5">
                <Button size="lg" variant="primary" onClick={() => void startInstall(update)}>
                  <CloudDownload className="h-4 w-4" />
                  下载并安装
                </Button>
                <Button size="lg" variant="ghost" onClick={() => setDismissed(true)}>
                  暂不更新
                </Button>
              </div>
            )}
          </div>
        )}
      </div>
    </SettingCard>
  );
}

/** 选完目录后的二次确认：搬历史数据，还是从空白开始。先选方式，点确认才动手 */
function MigrateModal({ dir, sizeBytes, onClose }: { dir: string; sizeBytes: number; onClose: () => void }) {
  const [choice, setChoice] = useState<"migrate" | "fresh">("migrate");
  const [busy, setBusy] = useState(false);

  const apply = async () => {
    setBusy(true);
    try {
      await api.setStorageDir(dir, choice === "migrate");
      onClose();
      const yes = await ask("存储位置已保存。重启 MailHub 后完成迁移并生效，现在重启吗？", {
        title: "重启生效",
        okLabel: "立即重启",
        cancelLabel: "稍后再说",
      });
      if (yes) await system.restart();
    } catch (e) {
      toastError(e);
    } finally {
      setBusy(false);
    }
  };

  return (
    <SettingsDialog
      title="更改存储位置"
      widthClass="max-w-[32rem]"
      onClose={onClose}
      footer={
        <>
          <Button size="lg" variant="ghost" onClick={onClose}>
            取消
          </Button>
          <Button size="lg" variant="primary" disabled={busy} onClick={() => void apply()}>
            {busy ? "处理中…" : "确认更改"}
          </Button>
        </>
      }
    >
      <div className="space-y-3.5 pt-1">
        <SettingsField label="新目录">
          <div className="select-text break-all rounded-[0.643rem] border border-line bg-panel px-3 py-2 text-[0.857rem] leading-[1.6] text-fg-2">
            {dir}
          </div>
        </SettingsField>

        <div className="rounded-[0.643rem] bg-accent-soft px-3 py-2 text-[0.857rem] leading-[1.55] text-accent-fg">
          现有数据约 {fmtBytes(sizeBytes)}（邮件原文、索引、附件、通讯录）。选一个处理方式：
        </div>

        <div className="space-y-2">
          <OptionCard
            icon={<FolderInput className="h-4 w-4" />}
            title="迁移历史数据（推荐）"
            desc="重启后自动把现有数据整体搬过去，搬到一半断了下次启动会接着搬；同一块盘上瞬间完成。账号、设置原样保留。"
            selected={choice === "migrate"}
            onClick={() => setChoice("migrate")}
          />
          <OptionCard
            icon={<FolderPlus className="h-4 w-4" />}
            title="空目录重新开始"
            desc="旧目录的数据原样保留，新目录是空的：需要重新添加邮箱账号，或从备份文件恢复。"
            selected={choice === "fresh"}
            onClick={() => setChoice("fresh")}
          />
        </div>
      </div>
    </SettingsDialog>
  );
}

function OptionCard({
  icon,
  title,
  desc,
  selected,
  onClick,
}: {
  icon: ReactNode;
  title: string;
  desc: string;
  selected: boolean;
  onClick: () => void;
}) {
  return (
    <button
      type="button"
      aria-pressed={selected}
      onClick={onClick}
      className={cn(
        "flex w-full items-start gap-3 rounded-[0.714rem] border p-3 text-left transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent/45",
        selected ? "border-accent bg-accent-soft/35" : "border-line bg-panel hover:border-accent/60",
      )}
    >
      <span
        className={cn(
          "flex h-8 w-8 shrink-0 items-center justify-center rounded-[0.571rem]",
          selected ? "bg-accent text-white" : "bg-surface-2 text-fg-2",
        )}
      >
        {icon}
      </span>
      <span className="min-w-0 flex-1">
        <span className="block text-[0.929rem] font-medium leading-snug">{title}</span>
        <span className="mt-1 block text-[0.857rem] leading-[1.55] text-fg-2">{desc}</span>
      </span>
      <span
        className={cn(
          "mt-1 flex h-[1.143rem] w-[1.143rem] shrink-0 items-center justify-center rounded-full border-2",
          selected ? "border-accent" : "border-fg-3/50",
        )}
      >
        {selected && <span className="h-2 w-2 rounded-full bg-accent" />}
      </span>
    </button>
  );
}

function BackupSection() {
  const [mode, setMode] = useState<{ kind: "export" | "import"; path: string } | null>(null);

  const startExport = async () => {
    try {
      const day = new Date().toISOString().slice(0, 10);
      const path = await save({
        title: "备份保存到",
        defaultPath: `MailHub-备份-${day}.mailhubbak`,
        filters: [{ name: "MailHub 备份", extensions: ["mailhubbak"] }],
      });
      if (path) setMode({ kind: "export", path });
    } catch (e) {
      toastError(e);
    }
  };

  const startImport = async () => {
    try {
      const path = await open({
        title: "选择备份文件",
        multiple: false,
        filters: [{ name: "MailHub 备份", extensions: ["mailhubbak"] }],
      });
      if (typeof path === "string") setMode({ kind: "import", path });
    } catch (e) {
      toastError(e);
    }
  };

  return (
    <>
      <SettingCard
        title="备份与恢复"
        description="导出一个密码保护的备份文件（先压缩再加密），包含账号、授权码、通讯录、邮件组、本地文件夹、规则和归类、设置偏好；换电脑或重装后导入即可恢复（草稿不同步）。"
      >
        <div className="space-y-2.5 border-t border-line/70 px-4 py-3.5">
          <div className="text-[0.857rem] leading-[1.55] text-fg-2">备份文件使用 PBKDF2 + AES-256-GCM 加密，密码不会保存。</div>
          <div className="flex flex-wrap items-center gap-1.5">
            <Button size="lg" onClick={() => void startExport()}>
              <Archive className="h-4 w-4" />
              导出备份
            </Button>
            <Button size="lg" onClick={() => void startImport()}>
              <ArchiveRestore className="h-4 w-4" />
              从备份恢复
            </Button>
          </div>
        </div>
      </SettingCard>
      {mode && <BackupModal mode={mode} onClose={() => setMode(null)} />}
    </>
  );
}

function BackupModal({ mode, onClose }: { mode: { kind: "export" | "import"; path: string }; onClose: () => void }) {
  const [password, setPassword] = useState("");
  const [repeat, setRepeat] = useState("");
  const [errors, setErrors] = useState<{ password?: string; repeat?: string }>({});
  const [busy, setBusy] = useState(false);
  const pushToast = useUi((s) => s.pushToast);
  const qc = useQueryClient();

  const submit = async () => {
    if (busy) return;
    const next: { password?: string; repeat?: string } = {};
    if (mode.kind === "export") {
      if (password.length < 4) next.password = "密码至少 4 位，别忘了它";
      if (password !== repeat) next.repeat = "两次输入的密码不一样";
    } else if (!password) {
      next.password = "请填写备份密码";
    }
    if (next.password || next.repeat) {
      setErrors(next);
      return;
    }
    setErrors({});
    setBusy(true);
    try {
      if (mode.kind === "export") {
        const r = await api.exportBackup(password, mode.path);
        pushToast({ kind: "success", text: `备份完成：${r.accounts} 个账号、${r.contacts} 位联系人` });
        onClose();
      } else {
        const r = await api.importBackup(mode.path, password);
        pushToast({
          kind: "success",
          text: `恢复完成：账号 ${r.accounts} 个，新联系人 ${r.contacts_new} 位、保留已有 ${r.contacts_kept} 位，邮件组新建 ${r.groups_new} 个`,
        });
        await qc.invalidateQueries({ queryKey: ["accounts"] });
        await qc.invalidateQueries({ queryKey: ["settings"] });
        onClose();
      }
    } catch (e) {
      toastError(e);
    } finally {
      setBusy(false);
    }
  };

  return (
    <SettingsDialog
      title={mode.kind === "export" ? "导出备份" : "从备份恢复"}
      description={mode.kind === "export" ? "设置一个备份密码，恢复时需要输入同一个密码。" : "输入创建备份时设置的密码。"}
      widthClass="max-w-[30rem]"
      onClose={onClose}
      onSubmit={() => void submit()}
      footer={
        <>
          <Button size="lg" variant="ghost" onClick={onClose}>
            取消
          </Button>
          <Button size="lg" variant="primary" type="submit" disabled={busy}>
            {busy ? "处理中…" : mode.kind === "export" ? "开始备份" : "开始恢复"}
          </Button>
        </>
      }
    >
      <div className="space-y-3 pt-1">
        <div className="rounded-[0.643rem] border border-line bg-panel px-3 py-2.5 text-[0.857rem] leading-[1.55] text-fg-2">
          <span className="text-fg-3">{mode.kind === "export" ? "保存到" : "来源文件"}：</span>
          <span className="select-text break-all font-medium text-fg">{mode.path}</span>
        </div>
        <SettingsField id="backup-password" label="备份密码" error={errors.password}>
          <PasswordInput
            id="backup-password"
            value={password}
            error={errors.password}
            onChange={(e) => {
              setPassword(e.target.value);
              if (errors.password) setErrors((p) => ({ ...p, password: undefined }));
            }}
            autoFocus
            autoComplete="new-password"
          />
        </SettingsField>
        {mode.kind === "export" && (
          <SettingsField id="backup-repeat" label="再输一遍" error={errors.repeat}>
            <PasswordInput
              id="backup-repeat"
              value={repeat}
              error={errors.repeat}
              onChange={(e) => {
                setRepeat(e.target.value);
                if (errors.repeat) setErrors((p) => ({ ...p, repeat: undefined }));
              }}
              autoComplete="new-password"
            />
          </SettingsField>
        )}
        {mode.kind === "import" && (
          <p className="text-[0.857rem] leading-[1.6] text-fg-2">
            恢复会按邮箱对上现有账号并更新配置和授权码；通讯录、邮件组合并时新的修改优先，本地文件夹、规则、归类一并恢复，设置偏好用备份里的覆盖。
          </p>
        )}
      </div>
    </SettingsDialog>
  );
}

// ---------- MCP ----------

function McpTab() {
  const [cfg, setCfg] = useState<McpConfig | null>(null);
  useEffect(() => {
    void system.mcpConfig().then(setCfg).catch(toastError);
  }, []);
  const config = cfg ? JSON.stringify({ mcpServers: cfg.mcpServers }, null, 2) : "";
  const tools: [string, string][] = [
    ["mail_accounts", "列出账号、是否已存授权码、未读数、连接状态"],
    ["mail_account_add", "添加/更新邮箱账号（授权码存进系统凭据库）"],
    ["mail_list", "按文件夹列邮件（未读 / 星标 / 附件）"],
    ["mail_search", "全文搜索，支持 from: to: after: 等写法"],
    ["mail_read", "读一封邮件的正文和附件"],
    ["mail_send", "发邮件，可带附件"],
    ["mail_manage", "标已读、星标、移动、删除"],
    ["mail_contacts", "查联系人、增删、导入导出、批量打标签"],
    ["mail_groups", "邮件组（群发收件人集合）：建组、改组、删组"],
    ["mail_stats", "收发统计、活跃时段、来往最多的人"],
    ["mail_sync", "立即同步、查看同步状态"],
    ["mail_save_attachment", "把附件存到指定位置"],
    ["mail_backup", "云端账号：注册登录、备份同步、恢复"],
  ];

  return (
    <div className="space-y-3 px-5 pb-7">
      <SettingCard
        title="1. 复制下面的配置"
        description="把它加到支持 MCP 的 AI 助手的配置里。它只连接本机 MailHub，授权码由 MailHub 存进 Windows 凭据管理器，助手的返回和日志里不带授权码。"
      >
        <div className="px-4 pb-4 pt-3">
          <CopyBox label={cfg ? `本地服务端口 ${cfg.port}` : "正在读取…"} text={config} />
        </div>
      </SettingCard>

      <SettingCard title="2. 保持 MailHub 在运行">
        <div className="border-t border-line/70 px-4 py-3.5 text-[0.929rem] leading-[1.65] text-fg-2">
          最小化到托盘即可。助手调用时如果 MailHub 没开，mailhub-mcp 会自动把它拉起来。
        </div>
      </SettingCard>

      <SettingCard title="助手可以调用的工具">
        <div className="px-4 pb-4 pt-2">
          {tools.map(([name, desc]) => (
            <div
              key={name}
              className="flex flex-col gap-0.5 border-t border-line/70 py-2.5 first:border-t-0 @min-[24rem]:flex-row @min-[24rem]:items-baseline @min-[24rem]:gap-4"
            >
              <code className="font-mono text-[0.857rem] leading-[1.55] text-accent-fg @min-[24rem]:w-[11.5rem] @min-[24rem]:shrink-0">
                {name}
              </code>
              <span className="min-w-0 text-[0.929rem] leading-[1.5] text-fg-2">{desc}</span>
            </div>
          ))}
          <p className="mt-1 border-t border-line/70 pt-3 text-[0.857rem] leading-[1.6] text-fg-2">
            每个工具的完整参数说明见{" "}
            <a
              className="text-accent-fg underline underline-offset-2"
              href="https://mailhub-backup.meta-qa.cn/docs"
              target="_blank"
              rel="noreferrer"
            >
              在线文档（mailhub-backup.meta-qa.cn/docs）
            </a>
            ，可以直接把这个地址发给 AI 助手让它自己读。
          </p>
        </div>
      </SettingCard>
    </div>
  );
}

// ---------- 邮箱账号 ----------

function AccountsTab() {
  const accounts = useAccounts();
  const presets = usePresets();
  const qc = useQueryClient();
  const pushToast = useUi((s) => s.pushToast);
  const [editing, setEditing] = useState<Account | "new" | null>(null);

  const refresh = async () => {
    await qc.invalidateQueries({ queryKey: ["accounts"] });
    await qc.invalidateQueries({ queryKey: ["folders"] });
    await qc.invalidateQueries({ queryKey: ["drafts"] });
  };

  const remove = async (a: Account) => {
    const yes = await ask(`删除账号 ${a.email}？\n本地缓存的邮件会一起清掉，服务器上的邮件不受影响。`, {
      title: "删除账号",
      kind: "warning",
      okLabel: "删除",
      cancelLabel: "取消",
    });
    if (!yes) return;
    try {
      await api.deleteAccount(a.id);
      await refresh();
      pushToast({ kind: "info", text: `已删除 ${a.email}` });
    } catch (e) {
      toastError(e);
    }
  };

  const makeDefault = async (a: Account) => {
    try {
      await api.setDefaultAccount(a.id);
      await refresh();
    } catch (e) {
      toastError(e);
    }
  };

  if (editing) {
    return (
      <AccountForm
        account={editing === "new" ? null : editing}
        onDone={() => {
          setEditing(null);
          void refresh();
        }}
      />
    );
  }

  const list = accounts.data ?? [];
  const defaultCount = list.filter((a) => a.is_default).length;
  return (
    <div className="space-y-3 px-5 pb-7">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <span className="text-[0.857rem] text-fg-2">
          {list.length ? `${list.length} 个账号${defaultCount ? ` · ${defaultCount} 个默认发件` : ""}` : "还没有账号"}
        </span>
        <Button variant="primary" size="lg" onClick={() => setEditing("new")}>
          <Plus className="h-4 w-4" />
          添加邮箱
        </Button>
      </div>

      {list.length === 0 && accounts.isSuccess && (
        <div className="rounded-[0.929rem] border border-dashed border-line px-4 py-10 text-center text-[0.929rem] text-fg-2">
          还没有账号，点右上角「添加邮箱」
        </div>
      )}

      <div className="space-y-2.5">
        {list.map((a) => {
          const preset = presets.data?.find((p) => p.id === a.provider);
          const error = a.status.state === "error";
          const disabled = !a.enabled;
          const tone = disabled ? "neutral" : a.status.state === "idle" ? "success" : error ? "danger" : "neutral";
          return (
            <SettingCard key={a.id} className={cn(error && "border-danger/40")}>
              <div className="flex flex-col gap-3 p-4 @min-[26rem]:flex-row @min-[26rem]:items-center">
                <div className="flex min-w-0 flex-1 items-center gap-3">
                  <Avatar name={a.display_name} email={a.email} size={40} />
                  <div className="min-w-0 flex-1">
                    <div className="flex flex-wrap items-center gap-1.5">
                      <span className="truncate text-[0.964rem] font-semibold leading-snug text-fg">{a.label || a.email}</span>
                      {a.is_default && (
                        <span className="rounded-[0.357rem] bg-accent-soft px-1.5 py-0.5 text-[0.786rem] font-medium text-accent-fg">
                          默认发件
                        </span>
                      )}
                    </div>
                    <div className="mt-0.5 truncate text-[0.857rem] text-fg-2">
                      {a.email}
                      {preset ? ` · ${preset.name}` : ""}
                    </div>
                  </div>
                </div>
                <div className="flex shrink-0 items-center justify-between gap-3 @min-[26rem]:flex-col @min-[26rem]:items-end @min-[26rem]:justify-center">
                  <Pill tone={tone} dot={tone === "success"}>
                    {disabled ? "已停用" : stateText(a.status.state, a.has_password)}
                  </Pill>
                  <div className="text-[0.786rem] text-fg-3">
                    {a.status.state === "syncing" && a.status.syncing_folder
                      ? a.status.syncing_folder
                      : `上次同步 ${fmtRelative(a.status.last_sync)}`}
                  </div>
                </div>
              </div>
              {a.status.message && (
                <div
                  className={cn(
                    "mx-4 mb-3 rounded-[0.571rem] bg-surface-2/70 px-3 py-2 text-[0.857rem] leading-relaxed",
                    error ? "text-danger" : "text-fg-2",
                  )}
                >
                  {a.status.message}
                </div>
              )}
              <div className="flex flex-col gap-2 border-t border-line/70 bg-surface/45 px-4 py-2.5 @min-[26rem]:flex-row @min-[26rem]:items-center @min-[26rem]:justify-between">
                <div className="min-w-0 truncate text-[0.857rem] text-fg-2">
                  IMAP {a.imap.host}:{a.imap.port} · SMTP {a.smtp.host}:{a.smtp.port}
                </div>
                <div className="flex flex-wrap items-center gap-1.5">
                  {!a.is_default && (
                    <Button size="lg" onClick={() => void makeDefault(a)}>
                      设为默认
                    </Button>
                  )}
                  <Button size="lg" onClick={() => setEditing(a)}>
                    <Pencil className="h-4 w-4" />
                    编辑
                  </Button>
                  <Button size="lg" variant="danger-outline" onClick={() => void remove(a)}>
                    <Trash className="h-4 w-4" />
                    删除
                  </Button>
                </div>
              </div>
            </SettingCard>
          );
        })}
      </div>
    </div>
  );
}

function stateText(state: string, hasPassword: boolean): string {
  switch (state) {
    case "idle":
      return "已连接";
    case "syncing":
      return "同步中";
    case "connecting":
      return "连接中";
    case "error":
      return "出错";
    default:
      return hasPassword ? "离线" : "未填写授权码";
  }
}

// ---------- 云端账号 ----------

type CloudDialog = "register" | "login" | "password" | "delete" | null;

function CloudAccountSection() {
  const [status, setStatus] = useState<OnlineStatus | null>(null);
  const [dialog, setDialog] = useState<CloudDialog>(null);
  const [menu, setMenu] = useState<{ x: number; y: number } | null>(null);
  const [busy, setBusy] = useState(false);
  const pushToast = useUi((s) => s.pushToast);

  // ⋯ 里的低频操作；四字文案是用户定的，改措辞先问
  const moreItems: MenuItem[] = [
    { label: "修改密码", onClick: () => setDialog("password") },
    { label: "退出登录", onClick: () => void logout() },
    { separator: true, label: "" },
    { label: "永久删除", danger: true, onClick: () => setDialog("delete") },
  ];

  // 每 60 秒探测一次服务器，状态变化和失败提示都从这里来
  useEffect(() => {
    let alive = true;
    const load = async () => {
      try {
        const s = await api.onlineStatus(true);
        if (alive) setStatus(s);
      } catch {
        // 设置页里静默，下个周期再试
      }
    };
    void load();
    const t = setInterval(() => void load(), 60_000);
    return () => {
      alive = false;
      clearInterval(t);
    };
  }, []);

  const refresh = async () => setStatus(await api.onlineStatus(true));

  const uploadNow = async () => {
    setBusy(true);
    try {
      const r = await api.onlineUpload();
      pushToast({ kind: "success", text: `已同步，云端 v${r.version} · ${fmtBytes(r.size)}；云端的新改动已合并进本机` });
      await refresh();
    } catch (e) {
      toastError(e);
    } finally {
      setBusy(false);
    }
  };

  const logout = async () => {
    setBusy(true);
    try {
      await api.onlineLogout();
      pushToast({ kind: "info", text: "已退出云端账号，本机不再自动同步" });
      await refresh();
    } catch (e) {
      toastError(e);
    } finally {
      setBusy(false);
    }
  };

  if (!status) {
    return (
      <SettingCard title="云端账号">
        <div className="border-t border-line/70 px-4 py-3.5 text-[0.929rem] text-fg-2">正在读取账号状态…</div>
      </SettingCard>
    );
  }

  if (!status.enabled) {
    return (
      <>
        <SettingCard
          title="云端账号"
          description="注册一个云端账号，邮箱账号、授权码、通讯录、邮件组、本地文件夹、规则和归类、设置偏好会自动压缩加密同步到备份服务器（草稿不同步；分栏比例、折叠账号只存本机）；换电脑用同一个账号登录就能找回来。密码不出本机，服务器只存密文。"
        >
          <div className="space-y-3 border-t border-line/70 px-4 py-3.5">
            {status.needs_relogin && (
              <div className="flex items-start gap-2 rounded-[0.643rem] border border-warning/40 bg-warning/5 px-3 py-2.5 text-[0.857rem] leading-[1.55]">
                <TriangleAlert className="mt-0.5 h-4 w-4 shrink-0 text-warning" />
                <span>
                  账号 <b>{status.username}</b> 需要重新登录（换机恢复或登录已过期），本机暂停同步。用原来的用户名和密码登录即可接着用。
                </span>
              </div>
            )}
            <div className="flex flex-wrap items-center gap-1.5">
              <Button size="lg" variant="primary" onClick={() => setDialog("register")}>
                <UserPlus className="h-4 w-4" />
                注册账号
              </Button>
              <Button size="lg" onClick={() => setDialog("login")}>
                <LogIn className="h-4 w-4" />
                登录
              </Button>
            </div>
          </div>
        </SettingCard>
        {dialog === "register" && (
          <CloudRegisterModal
            inviteRequired={status.invite_required === true}
            onClose={() => setDialog(null)}
            onDone={() => {
              setDialog(null);
              void refresh();
            }}
          />
        )}
        {dialog === "login" && (
          <CloudLoginModal
            defaultUsername={status.username}
            inviteRequired={status.invite_required === true}
            onClose={() => setDialog(null)}
            onDone={() => {
              setDialog(null);
              void refresh();
            }}
          />
        )}
      </>
    );
  }

  const fail = status.fail_count > 0 && status.last_error;
  const tone = status.reachable === true ? "success" : status.reachable === false ? "danger" : "neutral";
  const statusLabel =
    status.reachable === true ? "服务器正常" : status.reachable === false ? "服务器连不上" : "未探测";

  return (
    <>
      <SettingCard
        title="云端账号"
        action={
          <Pill tone={tone} dot={status.reachable === true}>
            {statusLabel}
          </Pill>
        }
      >
        <div className="px-4 pb-3 pt-1">
          <div className="flex flex-wrap items-center gap-x-2 gap-y-1">
            <span className="inline-flex items-center gap-1.5 text-[0.929rem] font-medium text-fg">
              {status.reachable === true ? (
                <ShieldCheck className="h-4 w-4 shrink-0 text-success" />
              ) : (
                <CloudOff className={cn("h-4 w-4 shrink-0", status.reachable === false ? "text-danger" : "text-fg-3")} />
              )}
              {status.username}
            </span>
            <span className="select-text truncate text-[0.857rem] text-fg-2" title={status.server}>
              {status.server}
            </span>
          </div>
        </div>

        <div className="grid grid-cols-1 gap-2 px-4 pb-3 @min-[23rem]:grid-cols-3">
          <div className="rounded-[0.643rem] border border-line/70 bg-surface px-3 py-2">
            <div className="text-[0.857rem] text-fg-2">上次上传</div>
            <div className="mt-0.5 text-[0.929rem] font-semibold text-fg">
              {status.last_upload_at > 0 ? fmtRelative(status.last_upload_at) : "还没有"}
            </div>
          </div>
          <div className="rounded-[0.643rem] border border-line/70 bg-surface px-3 py-2">
            <div className="text-[0.857rem] text-fg-2">云端版本</div>
            <div className="mt-0.5 truncate text-[0.929rem] font-semibold text-fg">
              {status.last_version > 0 ? `v${status.last_version} · ${fmtBytes(status.last_bytes)}` : "—"}
            </div>
          </div>
          <div className="rounded-[0.643rem] border border-line/70 bg-surface px-3 py-2">
            <div className="text-[0.857rem] text-fg-2">自动上传</div>
            <div className="mt-0.5 text-[0.929rem] font-semibold text-fg">已开启</div>
          </div>
        </div>

        <div className="mx-4 mb-3 flex items-start gap-2 rounded-[0.643rem] border border-line/70 bg-bg/50 px-3 py-2.5 text-[0.857rem] leading-[1.55] text-fg-2">
          <ShieldCheck className="mt-0.5 h-4 w-4 shrink-0" />
          <span>
            账号、通讯录资料、邮件组、本地文件夹、规则、邮件归类、设置偏好有变化时自动上传（草稿和联系人来往统计不同步；分栏比例、折叠账号只存本机）；备份先压缩再加密。换电脑登录同一账号，改动会先合并再上传，删除操作也会同步，不会互相覆盖。密码只在本机参与密钥派生，服务器只保存密文。
          </span>
        </div>

        {status.needs_relogin ? (
          <div className="mx-4 mb-3 flex flex-wrap items-center gap-2 rounded-[0.643rem] border border-warning/40 bg-warning/5 px-3 py-2.5 text-[0.857rem] leading-[1.55]">
            <TriangleAlert className="h-4 w-4 shrink-0 text-warning" />
            <span className="min-w-0 flex-1">登录已过期，本机暂停同步。重新登录后接着用，数据不会丢。</span>
            <Button size="lg" variant="primary" onClick={() => setDialog("login")}>
              重新登录
            </Button>
          </div>
        ) : (
          fail && (
            <div className="mx-4 mb-3 flex items-start gap-2 rounded-[0.643rem] border border-danger/40 bg-danger/5 px-3 py-2.5 text-[0.857rem] leading-[1.55] text-danger">
              <TriangleAlert className="mt-0.5 h-4 w-4 shrink-0" />
              <span>
                上传失败 {status.fail_count} 次：{status.last_error}
              </span>
            </div>
          )
        )}

        <div className="flex flex-wrap items-center gap-1.5 border-t border-line/70 px-4 py-3">
          <Button size="lg" variant="primary" disabled={busy} onClick={() => void uploadNow()}>
            <RefreshCw className="h-4 w-4" />
            自动同步
          </Button>
          <span className="flex-1" />
          <SettingsIconButton
            label="更多操作"
            disabled={busy}
            className="border border-line bg-panel"
            onClick={(e) => {
              const r = e.currentTarget.getBoundingClientRect();
              setMenu({ x: r.right, y: r.bottom + 4 });
            }}
          >
            <MoreHorizontal className="h-4 w-4" />
          </SettingsIconButton>
        </div>
      </SettingCard>

      {menu && <ContextMenu x={menu.x} y={menu.y} items={moreItems} onClose={() => setMenu(null)} />}
      {dialog === "login" && (
        <CloudLoginModal
          defaultUsername={status.username}
          inviteRequired={status.invite_required === true}
          onClose={() => setDialog(null)}
          onDone={() => {
            setDialog(null);
            void refresh();
          }}
        />
      )}
      {dialog === "password" && (
        <CloudPasswordModal
          onClose={() => setDialog(null)}
          onDone={() => {
            setDialog(null);
            void refresh();
          }}
        />
      )}
      {dialog === "delete" && (
        <CloudDeleteModal
          onClose={() => setDialog(null)}
          onDone={() => {
            setDialog(null);
            void refresh();
          }}
        />
      )}
    </>
  );
}

function CloudPasswordModal({ onClose, onDone }: { onClose: () => void; onDone: () => void }) {
  const [password, setPassword] = useState("");
  const [repeat, setRepeat] = useState("");
  const [errors, setErrors] = useState<{ password?: string; repeat?: string }>({});
  const [busy, setBusy] = useState(false);
  const pushToast = useUi((s) => s.pushToast);

  const submit = async () => {
    if (busy) return;
    const next: { password?: string; repeat?: string } = {};
    if (password.length < 6) next.password = "密码至少 6 位";
    if (password !== repeat) next.repeat = "两次输入的密码不一样";
    if (next.password || next.repeat) {
      setErrors(next);
      return;
    }
    setErrors({});
    setBusy(true);
    try {
      await api.onlineChangePassword(password);
      pushToast({ kind: "success", text: "密码已更改，服务器上的旧版本已清空；其它电脑要重新登录" });
      onDone();
    } catch (e) {
      toastError(e);
    } finally {
      setBusy(false);
    }
  };

  return (
    <SettingsDialog
      title="更改密码"
      description="当前数据会用新密码重新加密上传；服务器上旧密码加密的历史版本会被清掉（它们用新密码解不开）。其它登录过这个账号的电脑会退出，要用新密码重新登录。"
      widthClass="max-w-[30rem]"
      onClose={onClose}
      onSubmit={() => void submit()}
      footer={
        <>
          <Button size="lg" variant="ghost" onClick={onClose}>
            取消
          </Button>
          <Button size="lg" variant="primary" type="submit" disabled={busy}>
            {busy ? "处理中…" : "更改"}
          </Button>
        </>
      }
    >
      <div className="space-y-3 pt-1">
        <SettingsField id="cloud-password" label="新密码" error={errors.password}>
          <PasswordInput
            id="cloud-password"
            value={password}
            error={errors.password}
            onChange={(e) => {
              setPassword(e.target.value);
              if (errors.password) setErrors((p) => ({ ...p, password: undefined }));
            }}
            autoFocus
            autoComplete="new-password"
          />
        </SettingsField>
        <SettingsField id="cloud-repeat" label="再输一遍" error={errors.repeat}>
          <PasswordInput
            id="cloud-repeat"
            value={repeat}
            error={errors.repeat}
            onChange={(e) => {
              setRepeat(e.target.value);
              if (errors.repeat) setErrors((p) => ({ ...p, repeat: undefined }));
            }}
            autoComplete="new-password"
          />
        </SettingsField>
      </div>
    </SettingsDialog>
  );
}

/** 永久删除云端账号：两步确认——先输云端密码验明本人，再手输「永久删除」四个字放行 */
function CloudDeleteModal({ onClose, onDone }: { onClose: () => void; onDone: () => void }) {
  const [step, setStep] = useState<1 | 2>(1);
  const [password, setPassword] = useState("");
  const [confirmText, setConfirmText] = useState("");
  const [passwordError, setPasswordError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const pushToast = useUi((s) => s.pushToast);

  const remove = async () => {
    if (busy || confirmText !== "永久删除") return;
    setBusy(true);
    try {
      await api.onlineUnlink(true, password);
      pushToast({ kind: "info", text: "云端账号已永久删除，本机邮件数据不受影响" });
      onDone();
    } catch (e) {
      toastError(e);
    } finally {
      setBusy(false);
    }
  };

  const advance = () => {
    if (!password.trim()) {
      setPasswordError("请输入云端密码");
      return;
    }
    setPasswordError(null);
    setStep(2);
  };

  return (
    <SettingsDialog
      title="永久删除云端账号"
      widthClass="max-w-[30rem]"
      onClose={onClose}
      onSubmit={() => (step === 1 ? advance() : void remove())}
      footer={
        step === 1 ? (
          <>
            <Button size="lg" variant="ghost" onClick={onClose}>
              取消
            </Button>
            <Button size="lg" variant="danger" type="submit" disabled={!password.trim()}>
              下一步
            </Button>
          </>
        ) : (
          <>
            <Button size="lg" variant="ghost" onClick={() => setStep(1)}>
              上一步
            </Button>
            <Button size="lg" variant="danger" type="submit" disabled={confirmText !== "永久删除" || busy}>
              {busy ? "删除中…" : "永久删除"}
            </Button>
          </>
        )
      }
    >
      <div className="space-y-3 pt-1">
        <div className="flex items-start gap-2 rounded-[0.643rem] border border-danger/40 bg-danger/5 px-3 py-2.5 text-[0.857rem] leading-[1.55] text-danger">
          <TriangleAlert className="mt-0.5 h-4 w-4 shrink-0" />
          <span>
            {step === 1
              ? "服务器上的账号和全部备份密文会被删除，无法撤销。本机的邮件数据不受影响。只是想在这台电脑上停止同步的话，用「退出登录」就够了。"
              : "最后一步：删除后所有设备都会退出登录，服务器上的密文不可找回。"}
          </span>
        </div>
        {step === 1 ? (
          <SettingsField
            id="cloud-delete-password"
            label="云端密码"
            hint="输入当前云端账号的密码，确认是本人操作"
            error={passwordError}
          >
            <PasswordInput
              id="cloud-delete-password"
              value={password}
              error={passwordError}
              onChange={(e) => {
                setPassword(e.target.value);
                if (passwordError) setPasswordError(null);
              }}
              autoFocus
              autoComplete="current-password"
            />
          </SettingsField>
        ) : (
          <SettingsField id="cloud-delete-confirm" label="输入「永久删除」四个字确认" hint="输入一致后删除按钮才可用">
            <SettingsInput
              id="cloud-delete-confirm"
              value={confirmText}
              onChange={(e) => setConfirmText(e.target.value)}
              autoFocus
              placeholder="永久删除"
            />
          </SettingsField>
        )}
      </div>
    </SettingsDialog>
  );
}
