// 设置窗口：通用、邮箱账号、MCP 接入。

import { useQueryClient } from "@tanstack/react-query";
import { ask, open, save } from "@tauri-apps/plugin-dialog";
import { type Update } from "@tauri-apps/plugin-updater";
import { Archive, ArchiveRestore, CloudDownload, CloudOff, FolderInput, FolderPlus, KeyRound, LogIn, LogOut, Pencil, Plus, RefreshCw, Settings, ShieldCheck, Trash, Trash2, TriangleAlert, UserPlus, Users } from "lucide-react";
import { useEffect, useState, type ReactNode } from "react";

import { AccountForm } from "./AccountForm";
import { Avatar } from "./Avatar";
import { Button, CopyBox, Field, Input, Modal, Select, Toggle } from "./ui";
import { api, system } from "../lib/api";
import { cn } from "../lib/cn";
import { fmtRelative } from "../lib/format";
import { useAccounts, usePresets, useSettings } from "../lib/queries";
import { useUpdate } from "../lib/updater";
import { toastError, useUi, type SettingsTab } from "../lib/store";
import type { Account, AppInfo, AppSettings, McpConfig, OnlineRegisterResult, OnlineStatus, StorageInfo } from "../lib/types";

const TABS: { key: SettingsTab; label: string; icon: ReactNode }[] = [
  { key: "general", label: "通用", icon: <Settings className="h-4 w-4" /> },
  { key: "accounts", label: "邮箱账号", icon: <Users className="h-4 w-4" /> },
  { key: "mcp", label: "MCP 接入", icon: <KeyRound className="h-4 w-4" /> },
];

export function SettingsModal() {
  const open = useUi((s) => s.settingsOpen);
  const tab = useUi((s) => s.settingsTab);
  const setTab = useUi((s) => s.openSettings);
  const close = useUi((s) => s.closeSettings);
  return (
    <Modal open={open} onClose={close} title="设置" width="max-w-3xl" className="h-[78vh]">
      <div className="flex h-full">
        <div className="flex w-44 shrink-0 flex-col gap-0.5 border-r border-line bg-bg p-2">
          {TABS.map((t) => (
            <button
              key={t.key}
              type="button"
              onClick={() => setTab(t.key)}
              className={cn(
                "flex h-9 items-center gap-2.5 rounded-md px-3 text-left text-sm transition-colors",
                tab === t.key ? "bg-accent-soft font-medium text-accent-fg" : "text-fg-2 hover:bg-surface-2 hover:text-fg",
              )}
            >
              {t.icon}
              {t.label}
            </button>
          ))}
        </div>
        {tab === "general" ? (
          <GeneralTab />
        ) : (
          <div className="min-w-0 flex-1 overflow-y-auto p-6">
            {tab === "accounts" && <AccountsTab />}
            {tab === "mcp" && <McpTab />}
          </div>
        )}
      </div>
    </Modal>
  );
}

// ---------- 通用 ----------

function GeneralTab() {
  const jump = useUi((s) => s.updateSectionJump);
  const { data } = useSettings();
  const qc = useQueryClient();
  const pushToast = useUi((s) => s.pushToast);
  const [form, setForm] = useState<AppSettings | null>(null);
  useEffect(() => {
    if (data && !form) setForm(data);
  }, [data, form]);
  // 侧栏点版本号进来：弹窗渲染好之后把「更新」区块滚到可视区
  useEffect(() => {
    if (jump === 0) return;
    let tries = 0;
    const t = setInterval(() => {
      const el = document.getElementById("update-section");
      if (el) {
        el.scrollIntoView({ behavior: "smooth", block: "start" });
        clearInterval(t);
      } else if (++tries > 10) clearInterval(t);
    }, 100);
    return () => clearInterval(t);
  }, [jump]);
  if (!form) return null;
  const set = <K extends keyof AppSettings>(k: K, v: AppSettings[K]) => setForm({ ...form, [k]: v });

  const save = async () => {
    try {
      const saved = await api.saveSettings(form);
      qc.setQueryData(["settings"], saved);
      pushToast({ kind: "success", text: "设置已保存" });
    } catch (e) {
      toastError(e);
    }
  };

  return (
    // 保存条钉在弹窗底边、滚动区独立：原来 sticky 悬在带底部内边距的滚动区里，
    // 条下面会露出还没滚到的正文
    <div className="flex h-full min-w-0 flex-1 flex-col">
      <div className="mx-auto min-h-0 w-full max-w-xl flex-1 space-y-6 overflow-y-auto px-6 py-6">
      <Section title="外观">
        <div className="grid grid-cols-2 gap-4">
          <Field label="主题">
            <Select value={form.theme} onChange={(e) => set("theme", e.target.value)}>
              <option value="system">跟随系统</option>
              <option value="light">浅色</option>
              <option value="dark">深色</option>
            </Select>
          </Field>
          <Field label="字号">
            <Select value={form.font_scale} onChange={(e) => set("font_scale", e.target.value)}>
              <option value="small">紧凑</option>
              <option value="normal">标准</option>
              <option value="large">偏大</option>
            </Select>
          </Field>
        </div>
      </Section>

      <Section title="阅读">
        <Field label="阅读窗格（右侧显示邮件内容）">
          <Select value={form.reading_pane} onChange={(e) => set("reading_pane", e.target.value)}>
            <option value="right">在右侧显示</option>
            <option value="off">不显示，点开后再看</option>
          </Select>
        </Field>
        <div className="mt-3 flex items-center gap-6">
          <Toggle checked={form.mark_read_on_open} onChange={(v) => set("mark_read_on_open", v)} label="打开邮件后标为已读" />
          {form.mark_read_on_open && (
            <div className="flex items-center gap-2 text-[0.929rem] text-fg-2">
              延迟
              <Select value={String(form.mark_read_delay_ms)} onChange={(e) => set("mark_read_delay_ms", Number(e.target.value))} className="w-28">
                <option value="0">立即</option>
                <option value="800">稍等 1 秒</option>
                <option value="3000">3 秒</option>
              </Select>
            </div>
          )}
        </div>
        <div className="mt-2">
          <Toggle checked={form.notifications} onChange={(v) => set("notifications", v)} label="有新邮件时弹出系统通知" />
        </div>
      </Section>

      <Section title="行为">
        <Toggle checked={form.minimize_to_tray} onChange={(v) => set("minimize_to_tray", v)} label="关闭窗口时收进托盘，不退出（照常收信）" />
        <Toggle checked={form.autostart} onChange={(v) => set("autostart", v)} label="开机自动启动（在托盘里安静运行）" />
      </Section>

      <Section title="通讯录">
        <Field
          label="外部通讯录文件"
          hint="和其它工具共用的通讯录（global-mail 的 contacts.json）。通讯录页的“导入 / 导出”读写的就是它；留空则用默认位置。"
        >
          <Input value={form.external_contacts_path} onChange={(e) => set("external_contacts_path", e.target.value)} placeholder="~/.zcode/mail-contacts/contacts.json" />
        </Field>
      </Section>

      <DataInfo />

      <UpdateSection />

      <BackupSection />

      <CloudAccountSection />
      </div>

      <div className="shrink-0 border-t border-line bg-surface px-6 py-3 text-right">
        <Button variant="primary" onClick={() => void save()}>
          保存
        </Button>
      </div>
    </div>
  );
}

function Section({ title, children, id }: { title: string; children: ReactNode; id?: string }) {
  return (
    <section id={id}>
      <h3 className="mb-3 border-b border-line pb-2 text-[0.929rem] font-semibold text-fg-3">{title}</h3>
      <div className="space-y-1">{children}</div>
    </section>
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
    <Section title="数据">
      <div className="space-y-2 text-[0.929rem]">
        <div className="flex items-center gap-3">
          <span className="w-16 shrink-0 text-fg-3">数据目录</span>
          <span className="select-text min-w-0 flex-1 truncate text-fg-2" title={storage?.data_dir ?? info?.data_dir}>
            {storage?.data_dir ?? info?.data_dir ?? "…"}
            {storage && <span className="ml-2 text-xs text-fg-3">{fmtBytes(storage.size_bytes)}</span>}
          </span>
          {storage?.changeable && (
            <Button size="sm" onClick={() => void pickDir()}>
              <FolderInput className="h-3.5 w-3.5" />
              更改位置
            </Button>
          )}
        </div>
        <div className="flex items-center gap-3">
          <span className="w-16 shrink-0 text-fg-3">日志</span>
          <Button size="sm" onClick={() => system.showInFolder(info?.log_dir ?? "").catch(toastError)}>
            打开日志目录
          </Button>
          <span className="text-xs text-fg-3">出问题时看这里，日志保留最近 7 天</span>
        </div>
        <div className="text-xs text-fg-3">MailHub 版本 {info?.version}</div>
      </div>
      {picked && <MigrateModal dir={picked} sizeBytes={storage?.size_bytes ?? 0} onClose={() => setPicked(null)} />}
    </Section>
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
  // 当前版本和检查结果放同一行：原来当前版本在「数据」区块、新版本在这里，隔着一段不好对照
  const [version, setVersion] = useState("");
  useEffect(() => {
    void system.info().then((i) => setVersion(i.version)).catch(() => {});
  }, []);
  const cur = version ? `当前版本 v${version}` : "";
  const statusLine = phase === "available" && update
    ? `${cur}　→　新版本 v${update.version}`
    : phase === "latest"
      ? `${cur}　·　已是最新版本`
      : phase === "checking"
        ? `${cur}　·　正在检查更新…`
        : phase === "error"
          ? `${cur}　·　检查失败`
          : cur;
  // 下载安装是本组件的事：进行中的进度和装完待重启都是局部状态
  const [install, setInstall] = useState<null | { got: number; total: number | null } | "done">(null);
  // 「暂不更新」只收起这一块：红点保留，再点检查更新会重新展开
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

  return (
    <Section title="更新" id="update-section">
      <div className="space-y-3 text-[0.929rem]">
        {cur && <div className="font-medium text-fg">{statusLine}</div>}
        {phase === "error" && <div className="text-danger">{error}</div>}
        {(phase === "never" || (phase === "available" && dismissed)) && (
          <div className="flex items-center gap-3">
            <Button size="sm" onClick={() => void runCheck()}>
              <RefreshCw className="h-3.5 w-3.5" />
              检查更新
            </Button>
            <span className="text-xs text-fg-3">启动时会自动检查一次；不自动下载，装不装由你决定</span>
          </div>
        )}
        {phase === "checking" && (
          <div className="flex items-center gap-3 text-fg-2">
            <RefreshCw className="h-3.5 w-3.5 animate-spin" />
          </div>
        )}
        {phase === "latest" && (
          <div className="flex items-center gap-3">
            <Button size="sm" variant="ghost" onClick={() => void runCheck()}>
              再查一次
            </Button>
          </div>
        )}
        {phase === "error" && (
          <Button size="sm" onClick={() => void runCheck()}>
            重试
          </Button>
        )}
        {phase === "available" && update && !dismissed && (
          <div className="space-y-2">
            {install && install !== "done" && install.total != null && (
              <div className="text-xs text-fg-3">共 {fmtMB(install.total)}</div>
            )}
            {update.body && (
              <div className="max-h-32 overflow-y-auto rounded-md bg-surface-2 px-3 py-2 text-xs leading-relaxed text-fg-3">
                <div className="mb-1 font-medium text-fg-2">v{update.version} 更新内容</div>
                <div className="whitespace-pre-wrap">{update.body}</div>
              </div>
            )}
            {install === "done" ? (
              <div className="flex items-center gap-3">
                <span className="text-fg-2">安装完成，重启后生效</span>
                <Button size="sm" variant="primary" onClick={restart}>
                  立即重启
                </Button>
              </div>
            ) : install ? (
              <div className="text-fg-2">
                正在下载安装… {fmtMB(install.got)}
                {install.total != null && ` / ${fmtMB(install.total)}`}
                <span className="ml-2 text-xs text-fg-3">装好后会提示重启</span>
              </div>
            ) : (
              <div className="flex items-center gap-3">
                <Button size="sm" variant="primary" onClick={() => void startInstall(update)}>
                  <CloudDownload className="h-3.5 w-3.5" />
                  下载并安装
                </Button>
                <Button size="sm" variant="ghost" onClick={() => setDismissed(true)}>
                  暂不更新
                </Button>
              </div>
            )}
          </div>
        )}
      </div>
    </Section>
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
    <Modal
      open
      onClose={onClose}
      title="更改存储位置"
      width="max-w-lg"
      footer={
        <>
          <Button variant="ghost" onClick={onClose}>
            取消
          </Button>
          <Button variant="primary" disabled={busy} onClick={() => void apply()}>
            确认更改
          </Button>
        </>
      }
    >
      <div className="space-y-4 p-5 text-sm">
        <Field label="新目录">
          <div className="select-text rounded-md border border-line bg-surface-2/60 px-3 py-2 break-all leading-relaxed">{dir}</div>
        </Field>

        <div className="rounded-md bg-accent-soft px-3 py-2 text-accent-fg">
          现有数据约 {fmtBytes(sizeBytes)}（邮件原文、索引、附件、通讯录）。选一个处理方式：
        </div>

        <div className="space-y-2.5">
          <OptionCard
            icon={<FolderInput className="h-4.5 w-4.5" />}
            title="迁移历史数据（推荐）"
            desc="重启后自动把现有数据整体搬过去，搬到一半断了下次启动会接着搬；同一块盘上瞬间完成。账号、设置原样保留。"
            selected={choice === "migrate"}
            onClick={() => setChoice("migrate")}
          />
          <OptionCard
            icon={<FolderPlus className="h-4.5 w-4.5" />}
            title="空目录重新开始"
            desc="旧目录的数据原样保留，新目录是空的：需要重新添加邮箱账号，或从备份文件恢复。"
            selected={choice === "fresh"}
            onClick={() => setChoice("fresh")}
          />
        </div>
      </div>
    </Modal>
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
        "flex w-full items-start gap-3 rounded-lg border p-3.5 text-left transition-colors",
        selected ? "border-accent bg-accent-soft/40 ring-2 ring-accent/25" : "border-line bg-surface hover:border-accent/60",
      )}
    >
      <span
        className={cn(
          "flex h-9 w-9 shrink-0 items-center justify-center rounded-md",
          selected ? "bg-accent text-white" : "bg-surface-2 text-fg-2",
        )}
      >
        {icon}
      </span>
      <span className="min-w-0 flex-1">
        <span className="block font-medium">{title}</span>
        <span className="mt-1 block text-xs leading-relaxed text-fg-3">{desc}</span>
      </span>
      <span className={cn("mt-1.5 flex h-4 w-4 shrink-0 items-center justify-center rounded-full border-2", selected ? "border-accent" : "border-fg-3/50")}>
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
    <Section title="备份与恢复">
      <div className="text-xs leading-relaxed text-fg-3">
        把邮箱账号、授权码、通讯录和偏好设置打包成一个加密文件，换电脑时恢复。备份文件用密码加密，忘了密码就取不回授权码。
      </div>
      <div className="flex gap-2 pt-1">
        <Button onClick={() => void startExport()}>
          <Archive className="h-4 w-4" />
          备份
        </Button>
        <Button onClick={() => void startImport()}>
          <ArchiveRestore className="h-4 w-4" />
          恢复
        </Button>
      </div>
      {mode && <BackupModal mode={mode} onClose={() => setMode(null)} />}
    </Section>
  );
}

function BackupModal({ mode, onClose }: { mode: { kind: "export" | "import"; path: string }; onClose: () => void }) {
  const [password, setPassword] = useState("");
  const [repeat, setRepeat] = useState("");
  const [busy, setBusy] = useState(false);
  const pushToast = useUi((s) => s.pushToast);
  const qc = useQueryClient();

  const submit = async () => {
    if (mode.kind === "export") {
      if (password.length < 4) {
        pushToast({ kind: "warning", text: "密码至少 4 位，别忘了它" });
        return;
      }
      if (password !== repeat) {
        pushToast({ kind: "warning", text: "两次输入的密码不一样" });
        return;
      }
    } else if (!password) {
      return;
    }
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
    <Modal
      open
      onClose={onClose}
      title={mode.kind === "export" ? "备份" : "恢复"}
      width="max-w-md"
      footer={
        <>
          <Button onClick={onClose}>取消</Button>
          <Button variant="primary" disabled={busy} onClick={() => void submit()}>
            {busy ? "处理中…" : mode.kind === "export" ? "开始备份" : "开始恢复"}
          </Button>
        </>
      }
    >
      <div className="space-y-4 p-5">
        <div className="break-all text-[0.929rem] text-fg-2">
          {mode.kind === "export" ? "保存到：" : "来源文件："}
          <span className="select-text font-medium">{mode.path}</span>
        </div>
        <Field label="备份密码">
          <Input type="password" value={password} onChange={(e) => setPassword(e.target.value)} autoFocus />
        </Field>
        {mode.kind === "export" && (
          <Field label="再输一遍">
            <Input type="password" value={repeat} onChange={(e) => setRepeat(e.target.value)} />
          </Field>
        )}
        {mode.kind === "import" && (
          <div className="text-xs leading-relaxed text-fg-3">
            恢复会按邮箱对上现有账号并更新配置和授权码，通讯录按邮箱去重，偏好设置用备份里的覆盖。
          </div>
        )}
      </div>
    </Modal>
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
      <div>
        <AccountForm
          account={editing === "new" ? null : editing}
          onDone={() => {
            setEditing(null);
            void refresh();
          }}
        />
      </div>
    );
  }

  const list = accounts.data ?? [];
  return (
    <div className="mx-auto max-w-2xl">
      <div className="mb-4 flex items-center justify-between">
        <div>
          <div className="text-[1.071rem] font-semibold">邮箱账号</div>
          <div className="mt-0.5 text-[0.929rem] text-fg-3">支持 163 / 126 / QQ / Foxmail / 新浪 / 139 / 189 / 阿里云 / Gmail，以及任意 IMAP 邮箱</div>
        </div>
        <Button variant="primary" onClick={() => setEditing("new")}>
          <Plus className="h-4 w-4" />
          添加邮箱
        </Button>
      </div>

      {list.length === 0 && accounts.isSuccess && (
        <div className="rounded-lg border border-dashed border-line p-10 text-center text-fg-3">还没有账号，点右上角“添加邮箱”</div>
      )}

      <div className="space-y-2">
        {list.map((a) => {
          const preset = presets.data?.find((p) => p.id === a.provider);
          const error = a.status.state === "error";
          return (
            <div key={a.id} className={cn("rounded-lg border bg-surface p-4", error ? "border-danger/40" : "border-line")}>
              <div className="flex items-center gap-3">
                <Avatar name={a.display_name} email={a.email} size={40} />
                <div className="min-w-0 flex-1">
                  <div className="flex items-center gap-2">
                    <span className="truncate text-sm font-semibold">{a.label || a.email}</span>
                    {a.is_default && <span className="rounded bg-accent-soft px-1.5 py-px text-[0.786rem] font-medium text-accent-fg">默认发件</span>}
                    {!a.enabled && <span className="rounded bg-surface-2 px-1.5 py-px text-[0.786rem] text-fg-3">已停用</span>}
                  </div>
                  <div className="truncate text-[0.929rem] text-fg-2">
                    {a.label && a.label !== a.email ? `${a.email} · ` : ""}
                    {preset?.name ?? a.provider}
                  </div>
                </div>
                <div className="shrink-0 text-right text-[0.929rem]">
                  <div className={cn(error ? "text-danger" : a.status.state === "idle" ? "text-success" : "text-fg-2")}>
                    {stateText(a.status.state, a.has_password)}
                  </div>
                  <div className="text-xs text-fg-3">
                    {a.status.state === "syncing" && a.status.syncing_folder ? a.status.syncing_folder : `上次同步 ${fmtRelative(a.status.last_sync)}`}
                  </div>
                </div>
              </div>
              {a.status.message && <div className={cn("mt-2 rounded bg-surface-2 px-3 py-1.5 text-[0.929rem]", error ? "text-danger" : "text-fg-2")}>{a.status.message}</div>}
              <div className="mt-3 flex items-center gap-1">
                {!a.is_default && (
                  <Button size="sm" onClick={() => void makeDefault(a)}>
                    设为默认
                  </Button>
                )}
                <Button size="sm" variant="ghost" onClick={() => setEditing(a)}>
                  <Pencil className="h-3.5 w-3.5" />
                  编辑
                </Button>
                <span className="flex-1" />
                <Button size="sm" variant="danger" onClick={() => void remove(a)}>
                  <Trash className="h-3.5 w-3.5" />
                  删除
                </Button>
              </div>
            </div>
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

// ---------- MCP ----------

function McpTab() {
  const [cfg, setCfg] = useState<McpConfig | null>(null);
  useEffect(() => {
    void system.mcpConfig().then(setCfg).catch(toastError);
  }, []);
  const config = cfg ? JSON.stringify({ mcpServers: cfg.mcpServers }, null, 2) : "";

  return (
    <div className="mx-auto max-w-2xl space-y-5">
      <div>
        <div className="text-[1.071rem] font-semibold">让 AI 助手帮你收发邮件</div>
        <p className="mt-1 text-[0.929rem] leading-relaxed text-fg-2">
          MailHub 自带一个 MCP 服务（mailhub-mcp）。把它加到支持 MCP 的 AI 助手里，助手就能列邮件、搜邮件、读信、发信、看统计、同步通讯录、添加邮箱账号。
          它只连本机的 MailHub；邮箱授权码由 MailHub 存进 Windows 凭据管理器，助手的返回和日志里不带授权码。
        </p>
      </div>

      <div>
        <div className="mb-2 text-[0.929rem] font-semibold text-fg-3">1. 复制下面的配置，加到助手的 MCP 设置里</div>
        <CopyBox label={cfg ? `本地服务端口 ${cfg.port}` : "正在读取…"} text={config} />
      </div>

      <div>
        <div className="mb-2 text-[0.929rem] font-semibold text-fg-3">2. 保持 MailHub 在运行</div>
        <p className="text-[0.929rem] leading-relaxed text-fg-2">最小化到托盘即可。助手调用时如果 MailHub 没开，mailhub-mcp 会自动把它拉起来。</p>
      </div>

      <div>
        <div className="mb-2 text-[0.929rem] font-semibold text-fg-3">助手可以调用的工具</div>
        {/* 一行一个，工具名固定列宽对齐——两列网格挤在一起不好扫读 */}
        <div className="space-y-1 text-[0.929rem]">
          {[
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
          ].map(([name, desc]) => (
            <div key={name} className="flex items-center gap-3 rounded-md px-2 py-1.5 hover:bg-surface-2/60">
              <code className="w-48 shrink-0 truncate rounded bg-surface-2 px-2 py-0.5 font-mono text-[0.857rem] text-accent-fg">{name}</code>
              <span className="min-w-0 text-fg-2">{desc}</span>
            </div>
          ))}
          <p className="px-2 pt-2 text-[0.929rem] text-fg-3">
            每个工具的完整参数说明见{" "}
            <a className="text-accent-fg underline underline-offset-2" href="https://mailhub-backup.meta-qa.cn/docs" target="_blank" rel="noreferrer">
              在线文档（mailhub-backup.meta-qa.cn/docs）
            </a>
            ，可以直接把这个地址发给 AI 助手让它自己读。
          </p>
        </div>
      </div>
    </div>
  );
}

// ---------- 云端账号 ----------

type CloudDialog = "register" | "login" | "password" | "unlink" | "restore" | null;

function CloudAccountSection() {
  const [status, setStatus] = useState<OnlineStatus | null>(null);
  const [dialog, setDialog] = useState<CloudDialog>(null);
  const [busy, setBusy] = useState(false);
  const pushToast = useUi((s) => s.pushToast);
  const qc = useQueryClient();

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
      pushToast({ kind: "success", text: `已上传版本 v${r.version}（${fmtBytes(r.size)}）` });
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
      <Section title="云端账号">
        <div className="text-[0.929rem] text-fg-3">正在读取账号状态…</div>
      </Section>
    );
  }

  if (!status.enabled) {
    return (
      <Section title="云端账号">
        <div className="text-xs leading-relaxed text-fg-3">
          注册一个云端账号，邮箱账号、授权码、通讯录和偏好会自动加密同步到备份服务器；换电脑用同一个账号登录就能找回来。
          密码不出本机，服务器只存密文。
        </div>
        {status.needs_relogin && (
          <div className="flex items-start gap-2 rounded border border-warning/40 bg-warning/5 px-3 py-2 text-[0.929rem]">
            <TriangleAlert className="mt-0.5 h-4 w-4 shrink-0 text-warning" />
            <span>
              账号 <b>{status.username}</b> 的登录已过期，本机暂停同步。用原来的用户名和密码重新登录即可接着用。
            </span>
          </div>
        )}
        <div className="flex gap-2 pt-1">
          <Button variant="primary" onClick={() => setDialog("register")}>
            <UserPlus className="h-4 w-4" />
            注册账号
          </Button>
          <Button onClick={() => setDialog("login")}>
            <LogIn className="h-4 w-4" />
            登录
          </Button>
        </div>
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
            onClose={() => setDialog(null)}
            onDone={() => {
              setDialog(null);
              void refresh();
            }}
          />
        )}
      </Section>
    );
  }

  const fail = status.fail_count > 0 && status.last_error;
  return (
    <Section title="云端账号">
      <div className="space-y-2 rounded-lg border border-line bg-surface p-3 text-[0.929rem]">
        <div className="flex items-center gap-2">
          {status.reachable === true ? (
            <ShieldCheck className="h-4 w-4 text-success" />
          ) : status.reachable === false ? (
            <CloudOff className="h-4 w-4 text-danger" />
          ) : (
            <CloudOff className="h-4 w-4 text-fg-3" />
          )}
          <span className="font-medium">{status.username}</span>
          <span className="select-text min-w-0 flex-1 truncate text-fg-3" title={status.server}>
            {status.server}
          </span>
          <span className={cn("shrink-0 text-xs", status.reachable === true ? "text-success" : status.reachable === false ? "text-danger" : "text-fg-3")}>
            {status.reachable === true ? "服务器正常" : status.reachable === false ? "服务器连不上" : "未探测"}
          </span>
        </div>
        <div className="flex flex-wrap gap-x-4 gap-y-1 text-fg-2">
          <span>上次上传 {status.last_upload_at > 0 ? fmtRelative(status.last_upload_at) : "还没有"}</span>
          {status.last_version > 0 && (
            <span>
              云端 v{status.last_version} · {fmtBytes(status.last_bytes)}
            </span>
          )}
        </div>
        <div className="text-xs text-fg-3">账号、通讯录、偏好有变化时自动上传；换电脑登录同一账号，改动会先合并再上传，不会互相覆盖</div>
        {status.needs_relogin ? (
          <div className="flex items-center gap-2 rounded border border-warning/40 bg-warning/5 px-3 py-2 text-[0.929rem]">
            <TriangleAlert className="h-4 w-4 shrink-0 text-warning" />
            <span className="flex-1">登录已过期，本机暂停同步。重新登录后接着用，数据不会丢。</span>
            <Button size="sm" variant="primary" onClick={() => setDialog("login")}>
              重新登录
            </Button>
          </div>
        ) : (
          fail && (
            <div className="flex items-start gap-2 rounded border border-danger/40 bg-danger/5 px-3 py-2 text-[0.929rem] text-danger">
              <TriangleAlert className="mt-0.5 h-4 w-4 shrink-0" />
              <span>
                上传失败 {status.fail_count} 次：{status.last_error}
              </span>
            </div>
          )
        )}
        <div className="flex flex-wrap gap-1.5 pt-1">
          <Button size="sm" disabled={busy} onClick={() => void uploadNow()}>
            <RefreshCw className="h-3.5 w-3.5" />
            立即上传
          </Button>
          <Button size="sm" onClick={() => setDialog("restore")}>
            <CloudDownload className="h-3.5 w-3.5" />
            从云端恢复
          </Button>
          <Button size="sm" onClick={() => setDialog("password")}>改密码</Button>
          <span className="flex-1" />
          <Button size="sm" variant="ghost" disabled={busy} onClick={() => void logout()}>
            <LogOut className="h-3.5 w-3.5" />
            退出登录
          </Button>
          <Button size="sm" variant="danger" onClick={() => setDialog("unlink")}>
            <Trash2 className="h-3.5 w-3.5" />
            删除账号
          </Button>
        </div>
      </div>

      {dialog === "restore" && (
        <CloudRestoreModal
          onClose={() => setDialog(null)}
          onDone={() => {
            setDialog(null);
            void refresh();
            void qc.invalidateQueries({ queryKey: ["accounts"] });
            void qc.invalidateQueries({ queryKey: ["settings"] });
          }}
        />
      )}
      {dialog === "login" && (
        <CloudLoginModal
          defaultUsername={status.username}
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
      {dialog === "unlink" && (
        <CloudUnlinkModal
          onClose={() => setDialog(null)}
          onDone={() => {
            setDialog(null);
            void refresh();
          }}
        />
      )}
    </Section>
  );
}

/** 注册：用户名 + 密码（加密用），成功后自动传第一份备份 */
function CloudRegisterModal({ inviteRequired, onClose, onDone }: { inviteRequired: boolean; onClose: () => void; onDone: () => void }) {
  const [username, setUsername] = useState("");
  const [password, setPassword] = useState("");
  const [repeat, setRepeat] = useState("");
  const [invite, setInvite] = useState("");
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<OnlineRegisterResult | null>(null);
  const pushToast = useUi((s) => s.pushToast);

  const submit = async () => {
    const name = username.trim();
    if (name.length < 2) {
      pushToast({ kind: "warning", text: "用户名至少 2 位（字母、数字和 . _ - @）" });
      return;
    }
    if (password.length < 6) {
      pushToast({ kind: "warning", text: "密码至少 6 位，它保护着你的授权码" });
      return;
    }
    if (password !== repeat) {
      pushToast({ kind: "warning", text: "两次输入的密码不一样" });
      return;
    }
    setBusy(true);
    try {
      const r = await api.onlineRegister(name, password, invite || undefined);
      setResult(r);
    } catch (e) {
      toastError(e);
    } finally {
      setBusy(false);
    }
  };

  if (result) {
    return (
      <Modal open onClose={onDone} title="注册成功" width="max-w-md">
        <div className="space-y-4 p-5">
          <div className="text-[0.929rem] leading-relaxed text-fg-2">
            云端账号 <b>{result.username}</b> 已创建，第一份备份
            {result.upload?.version ? (
              <span>已上传（v{result.upload.version}），</span>
            ) : (
              <span className="text-danger">暂时没传上去：{result.upload?.error}（稍后会自动重试）。</span>
            )}
            以后换电脑，用这个用户名和密码登录就能同步回来。
          </div>
          <div className="text-xs leading-relaxed text-fg-3">密码请记牢：它加密着云端备份，忘了就解不开了。</div>
        </div>
        <div className="mt-4 flex justify-end">
          <Button variant="primary" onClick={onDone}>
            完成
          </Button>
        </div>
      </Modal>
    );
  }

  return (
    <Modal
      open
      onClose={onClose}
      title="注册云端账号"
      width="max-w-md"
      footer={
        <>
          <Button onClick={onClose}>取消</Button>
          <Button variant="primary" disabled={busy} onClick={() => void submit()}>
            {busy ? "注册中…" : "注册并开始备份"}
          </Button>
        </>
      }
    >
      <div className="space-y-4 p-5">
        <div className="text-[0.929rem] leading-relaxed text-fg-2">
          用户名在服务器上唯一；密码用来加密内容，只存在本机，服务器也看不到。两样都请记牢。
        </div>
        <Field label="用户名" hint="2-32 位，字母、数字和 . _ - @">
          <Input value={username} onChange={(e) => setUsername(e.target.value)} autoFocus placeholder="比如 fuly-backup" />
        </Field>
        <Field label="密码">
          <Input type="password" value={password} onChange={(e) => setPassword(e.target.value)} />
        </Field>
        <Field label="再输一遍">
          <Input type="password" value={repeat} onChange={(e) => setRepeat(e.target.value)} />
        </Field>
        {inviteRequired && (
          <Field label="邀请码" hint="这个备份服务开启了邀请制，向管理员要一个邀请码">
            <Input value={invite} onChange={(e) => setInvite(e.target.value)} />
          </Field>
        )}
      </div>
    </Modal>
  );
}

/** 登录已有账号（换电脑 / 会话过期）。成功后问一句要不要立刻恢复 */
function CloudLoginModal({ defaultUsername, onClose, onDone }: { defaultUsername: string; onClose: () => void; onDone: () => void }) {
  const [username, setUsername] = useState(defaultUsername);
  const [password, setPassword] = useState("");
  const [busy, setBusy] = useState(false);
  const pushToast = useUi((s) => s.pushToast);
  const qc = useQueryClient();

  const submit = async () => {
    if (!username.trim() || !password) {
      pushToast({ kind: "warning", text: "用户名和密码都要填" });
      return;
    }
    setBusy(true);
    try {
      await api.onlineLogin(username.trim(), password);
      onDone();
      pushToast({ kind: "success", text: `已登录 ${username.trim()}，之后改动自动同步` });
      const yes = await ask("要现在把服务器上的备份恢复到这台电脑吗？两边的数据会合并，不会互相覆盖。", {
        title: "同步云端数据",
        okLabel: "恢复",
        cancelLabel: "先不用",
      });
      if (yes) {
        const r = await api.onlineRestore(password);
        await qc.invalidateQueries({ queryKey: ["accounts"] });
        await qc.invalidateQueries({ queryKey: ["settings"] });
        pushToast({ kind: "success", text: `恢复完成：账号 ${r.accounts} 个，新联系人 ${r.contacts_new} 位，邮件组新建 ${r.groups_new} 个` });
      }
    } catch (e) {
      toastError(e);
    } finally {
      setBusy(false);
    }
  };

  return (
    <Modal
      open
      onClose={onClose}
      title="登录云端账号"
      width="max-w-md"
      footer={
        <>
          <Button onClick={onClose}>取消</Button>
          <Button variant="primary" disabled={busy} onClick={() => void submit()}>
            {busy ? "登录中…" : "登录"}
          </Button>
        </>
      }
    >
      <div className="space-y-4 p-5">
        <div className="text-[0.929rem] leading-relaxed text-fg-2">登录原来注册时用的用户名和密码，本机就会接入同一份云端备份。</div>
        <Field label="用户名">
          <Input value={username} onChange={(e) => setUsername(e.target.value)} autoFocus />
        </Field>
        <Field label="密码">
          <Input type="password" value={password} onChange={(e) => setPassword(e.target.value)} />
        </Field>
      </div>
    </Modal>
  );
}

function CloudRestoreModal({ onClose, onDone }: { onClose: () => void; onDone: () => void }) {
  const [password, setPassword] = useState("");
  const [busy, setBusy] = useState(false);
  const pushToast = useUi((s) => s.pushToast);
  const qc = useQueryClient();

  const submit = async () => {
    setBusy(true);
    try {
      const r = await api.onlineRestore(password || undefined);
      pushToast({
        kind: "success",
        text: `恢复完成：账号 ${r.accounts} 个，新联系人 ${r.contacts_new} 位、保留已有 ${r.contacts_kept} 位，邮件组新建 ${r.groups_new} 个`,
      });
      await qc.invalidateQueries({ queryKey: ["accounts"] });
      await qc.invalidateQueries({ queryKey: ["settings"] });
      onDone();
    } catch (e) {
      toastError(e);
    } finally {
      setBusy(false);
    }
  };

  return (
    <Modal
      open
      onClose={onClose}
      title="从云端恢复"
      width="max-w-md"
      footer={
        <>
          <Button onClick={onClose}>取消</Button>
          <Button variant="primary" disabled={busy} onClick={() => void submit()}>
            {busy ? "恢复中…" : "开始恢复"}
          </Button>
        </>
      }
    >
      <div className="space-y-4 p-5">
        <div className="rounded-lg border border-warning/50 bg-warning/5 p-3 text-[0.929rem] leading-relaxed text-fg-2">
          服务器上的最新备份会恢复到本机：按邮箱对上现有账号并更新配置和授权码，通讯录按邮箱去重，偏好设置用云端覆盖。本机多余的账号和联系人不受影响。
        </div>
        <Field label="密码" hint="留空 = 用本机已保存的密码">
          <Input type="password" value={password} onChange={(e) => setPassword(e.target.value)} autoFocus />
        </Field>
      </div>
    </Modal>
  );
}

function CloudPasswordModal({ onClose, onDone }: { onClose: () => void; onDone: () => void }) {
  const [password, setPassword] = useState("");
  const [repeat, setRepeat] = useState("");
  const [busy, setBusy] = useState(false);
  const pushToast = useUi((s) => s.pushToast);

  const submit = async () => {
    if (password.length < 6) {
      pushToast({ kind: "warning", text: "密码至少 6 位" });
      return;
    }
    if (password !== repeat) {
      pushToast({ kind: "warning", text: "两次输入的密码不一样" });
      return;
    }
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
    <Modal
      open
      onClose={onClose}
      title="更改密码"
      width="max-w-md"
      footer={
        <>
          <Button onClick={onClose}>取消</Button>
          <Button variant="primary" disabled={busy} onClick={() => void submit()}>
            {busy ? "处理中…" : "更改"}
          </Button>
        </>
      }
    >
      <div className="space-y-4 p-5">
        <div className="text-[0.929rem] leading-relaxed text-fg-2">
          当前数据会用新密码重新加密上传；服务器上旧密码加密的历史版本会被清掉（它们用新密码解不开）。其它登录过这个账号的电脑会退出，要用新密码重新登录。
        </div>
        <Field label="新密码">
          <Input type="password" value={password} onChange={(e) => setPassword(e.target.value)} autoFocus />
        </Field>
        <Field label="再输一遍">
          <Input type="password" value={repeat} onChange={(e) => setRepeat(e.target.value)} />
        </Field>
      </div>
    </Modal>
  );
}

/** 删除云端账号：服务器上的账号和全部备份一起删，本机退出登录 */
function CloudUnlinkModal({ onClose, onDone }: { onClose: () => void; onDone: () => void }) {
  const [busy, setBusy] = useState(false);
  const pushToast = useUi((s) => s.pushToast);

  const submit = async () => {
    const yes = await ask("确定删除云端账号？服务器上的全部备份会被删掉，无法撤销。本机数据不受影响，之后可以重新注册。", {
      title: "删除云端账号",
      kind: "warning",
      okLabel: "删除",
      cancelLabel: "取消",
    });
    if (!yes) return;
    setBusy(true);
    try {
      await api.onlineUnlink(true);
      pushToast({ kind: "info", text: "云端账号已删除，本机已退出登录" });
      onDone();
    } catch (e) {
      toastError(e);
    } finally {
      setBusy(false);
    }
  };

  return (
    <Modal
      open
      onClose={onClose}
      title="删除云端账号"
      width="max-w-md"
      footer={
        <>
          <Button onClick={onClose}>取消</Button>
          <Button variant="danger" disabled={busy} onClick={() => void submit()}>
            {busy ? "处理中…" : "删除账号"}
          </Button>
        </>
      }
    >
      <div className="space-y-4 p-5">
        <div className="flex items-start gap-2 rounded border border-danger/40 bg-danger/5 px-3 py-2 text-[0.929rem] text-danger">
          <TriangleAlert className="mt-0.5 h-4 w-4 shrink-0" />
          <span>服务器上的密文会全部删除，无法撤销。只是想在这台电脑上停止同步的话，用「退出登录」就够了。</span>
        </div>
      </div>
    </Modal>
  );
}
