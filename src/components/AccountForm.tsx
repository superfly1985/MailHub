// 添加 / 编辑邮箱账号。国内主流服务商只要填邮箱和授权码，服务器地址自动带出来。

import { CircleCheck, CircleX, LoaderCircle } from "lucide-react";
import { useState } from "react";

import { Button, Field, Input, Select, Toggle } from "./ui";
import { api } from "../lib/api";
import { cn } from "../lib/cn";
import { toastError, useUi } from "../lib/store";
import type { Account, AccountInput, AccountTestResult, Preset, Security, ServerConf } from "../lib/types";
import { usePresets } from "../lib/queries";

export function AccountForm({ account, onDone }: { account: Account | null; onDone: () => void }) {
  const presets = usePresets();
  const pushToast = useUi((s) => s.pushToast);

  const [email, setEmail] = useState(account?.email ?? "");
  const [authCode, setAuthCode] = useState("");
  const [displayName, setDisplayName] = useState(account?.display_name ?? "");
  const [label, setLabel] = useState(account?.label ?? "");
  // "" = 按邮箱域名自动识别
  const [provider, setProvider] = useState(account && isPreset(account.provider, presets.data) ? account.provider : account?.provider === "custom" ? "custom" : "");
  const [showAdvanced, setShowAdvanced] = useState(account?.provider === "custom");
  const [imap, setImap] = useState<ServerConf>(
    account?.imap ?? { host: "", port: 993, security: "ssl", username: "" },
  );
  const [smtp, setSmtp] = useState<ServerConf>(
    account?.smtp ?? { host: "", port: 465, security: "ssl", username: "" },
  );
  const [tlsMode, setTlsMode] = useState<string>(account?.tls_mode ?? "");
  const [initialDays, setInitialDays] = useState(account?.initial_sync_days || 90);
  const [poll, setPoll] = useState(account?.poll_interval_secs || 60);
  const [idle, setIdle] = useState(account?.idle_enabled ?? true);
  const [enabled, setEnabled] = useState(account?.enabled ?? true);
  const [testing, setTesting] = useState(false);
  const [testResult, setTestResult] = useState<AccountTestResult | null>(null);
  const [saving, setSaving] = useState(false);

  const detected = presets.data?.find((p) => p.domains.some((d) => email.trim().toLowerCase().endsWith(`@${d}`)));
  const effective = provider || detected?.id || "custom";
  const preset = presets.data?.find((p) => p.id === effective);
  const custom = effective === "custom";

  const buildInput = (): AccountInput => ({
    id: account?.id ?? null,
    email: email.trim(),
    display_name: displayName.trim(),
    label: label.trim(),
    provider: effective,
    auth_code: authCode.trim() ? authCode.trim() : null,
    imap: custom ? imap : null,
    smtp: custom ? smtp : null,
    tls_mode: tlsMode ? (tlsMode as AccountInput["tls_mode"]) : null,
    enabled,
    poll_interval_secs: poll,
    idle_enabled: idle,
    initial_sync_days: initialDays,
  });

  const test = async () => {
    setTesting(true);
    setTestResult(null);
    try {
      const r = await api.testAccount(buildInput());
      setTestResult(r);
    } catch (e) {
      toastError(e);
    } finally {
      setTesting(false);
    }
  };

  const save = async () => {
    if (!/^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(email.trim())) {
      pushToast({ kind: "error", text: "邮箱地址格式不对" });
      return;
    }
    if (!account && !authCode.trim()) {
      pushToast({ kind: "error", text: "请填写授权码" });
      return;
    }
    if (custom && (!imap.host.trim() || !smtp.host.trim())) {
      pushToast({ kind: "error", text: "自定义邮箱需要填写 IMAP 和 SMTP 服务器地址" });
      return;
    }
    setSaving(true);
    try {
      await api.saveAccount(buildInput());
      onDone();
    } catch (e) {
      toastError(e);
    } finally {
      setSaving(false);
    }
  };

  return (
    <div className="mx-auto max-w-2xl">
      <div className="mb-4 text-[1.071rem] font-semibold">{account ? "编辑账号" : "添加邮箱"}</div>

      <div className="space-y-4">
        <Field label="邮箱地址">
          <Input
            value={email}
            onChange={(e) => {
              setEmail(e.target.value);
              setTestResult(null);
            }}
            placeholder="name@163.com"
            autoFocus
          />
          <span className="mt-1.5 block text-xs text-fg-3">
            {custom ? "没识别出服务商，按自定义 IMAP/SMTP 处理" : `识别为：${preset?.name}`}
          </span>
        </Field>

        <Field label={account ? "授权码（不填就用已保存的）" : "授权码"}>
          <Input
            type="password"
            value={authCode}
            onChange={(e) => setAuthCode(e.target.value)}
            placeholder={account ? "••••••••••••" : "在邮箱网页版的设置里开启 IMAP/SMTP 后生成"}
          />
          <span className="mt-1.5 block text-xs leading-relaxed text-fg-3">{preset?.hint ?? "授权码不是登录密码，在邮箱网页版的设置里生成"}</span>
        </Field>

        <div className="grid grid-cols-2 gap-4">
          <Field label="发件署名" hint="收件人看到的名字，留空用邮箱">
            <Input value={displayName} onChange={(e) => setDisplayName(e.target.value)} placeholder="例如：张三" />
          </Field>
          <Field label="侧栏名称" hint="留空显示邮箱">
            <Input value={label} onChange={(e) => setLabel(e.target.value)} placeholder="工作 / 个人" />
          </Field>
        </div>

        <Field label="服务商">
          <Select value={provider} onChange={(e) => setProvider(e.target.value)}>
            <option value="">自动识别{detected ? `（${detected.name}）` : ""}</option>
            {presets.data?.map((p) => (
              <option key={p.id} value={p.id}>
                {p.name}
              </option>
            ))}
          </Select>
        </Field>

        {custom && (
          <div className="rounded-lg border border-line bg-bg p-4">
            <div className="mb-3 text-[0.929rem] font-semibold text-fg-2">服务器地址</div>
            <div className="grid grid-cols-2 gap-4">
              <ServerFields title="IMAP（收信）" conf={imap} onChange={setImap} />
              <ServerFields title="SMTP（发信）" conf={smtp} onChange={setSmtp} defaultPort={{ ssl: 465, starttls: 587, none: 25 }} />
            </div>
          </div>
        )}

        <button type="button" onClick={() => setShowAdvanced(!showAdvanced)} className="text-[0.929rem] text-accent hover:underline">
          {showAdvanced ? "收起高级设置" : "高级设置（证书校验、同步范围、检查频率）"}
        </button>
        {showAdvanced && (
          <div className="space-y-3 rounded-lg border border-line bg-bg p-4">
            <Field label="证书校验">
              <Select value={tlsMode} onChange={(e) => setTlsMode(e.target.value)}>
                <option value="">默认（网易系用兼容模式，其余严格校验）</option>
                <option value="strict">严格校验</option>
                <option value="compat">兼容模式（允许节点池证书主机名不完全匹配）</option>
                <option value="insecure">不校验（仅限公司自签证书的服务器）</option>
              </Select>
            </Field>
            <div className="grid grid-cols-2 gap-4">
              <Field label="首次同步范围" hint="只拉最近这些天的邮件头，更早的按需再取">
                <Select value={String(initialDays)} onChange={(e) => setInitialDays(Number(e.target.value))}>
                  {[7, 30, 90, 180, 365, 1095].map((d) => (
                    <option key={d} value={d}>
                      最近 {d} 天
                    </option>
                  ))}
                </Select>
              </Field>
              <Field label="检查新邮件间隔">
                <Select value={String(poll)} onChange={(e) => setPoll(Number(e.target.value))}>
                  {[15, 30, 60, 180, 600].map((s) => (
                    <option key={s} value={s}>
                      每 {s < 60 ? `${s} 秒` : `${s / 60} 分钟`}
                    </option>
                  ))}
                </Select>
              </Field>
            </div>
            <Toggle
              checked={idle}
              onChange={setIdle}
              label="优先用推送（IMAP IDLE）收新邮件"
            />
            <Toggle checked={enabled} onChange={setEnabled} label="启用这个账号" />
          </div>
        )}

        {testResult && (
          <div className={cn("rounded-lg border px-4 py-3 text-[0.929rem]", testResult.imap === null && testResult.smtp === null ? "border-success/50 bg-success/5" : "border-warning/50 bg-warning/5")}>
            <ResultRow ok={testResult.imap === null} text={testResult.imap ?? "连接成功"} label="IMAP 收信" />
            <ResultRow ok={testResult.smtp === null} text={testResult.smtp ?? "连接成功"} label="SMTP 发信" />
            {testResult.hint && <div className="mt-1.5 text-fg-2">{testResult.hint}</div>}
          </div>
        )}

        <div className="flex items-center justify-end gap-2 pt-2">
          <Button
            onClick={() => void test()}
            disabled={testing || !email.trim() || (!account && !authCode.trim()) || (custom && (!imap.host.trim() || !smtp.host.trim()))}
          >
            {testing ? <LoaderCircle className="h-4 w-4 animate-spin-slow" /> : null}
            测试连接
          </Button>
          <Button variant="ghost" onClick={onDone}>
            取消
          </Button>
          <Button variant="primary" onClick={() => void save()} disabled={saving}>
            保存
          </Button>
        </div>
      </div>
    </div>
  );
}

function isPreset(id: string, presets?: Preset[]) {
  return presets?.some((p) => p.id === id) ?? false;
}

const DEFAULT_IMAP_PORT: Record<Security, number> = { ssl: 993, starttls: 143, none: 143 };

function ServerFields({
  title,
  conf,
  onChange,
  defaultPort = DEFAULT_IMAP_PORT,
}: {
  title: string;
  conf: ServerConf;
  onChange: (c: ServerConf) => void;
  defaultPort?: Record<Security, number>;
}) {
  return (
    <div>
      <div className="mb-2 text-xs font-medium text-fg-3">{title}</div>
      <div className="space-y-2">
        <Input value={conf.host} onChange={(e) => onChange({ ...conf, host: e.target.value.trim() })} placeholder="imap.example.com" />
        <div className="flex gap-2">
          <Input
            type="number"
            value={conf.port}
            onChange={(e) => onChange({ ...conf, port: Number(e.target.value) || 0 })}
            className="w-24"
            title="端口"
          />
          <Select
            value={conf.security}
            onChange={(e) => {
              const security = e.target.value as Security;
              onChange({ ...conf, security, port: defaultPort[security] });
            }}
          >
            <option value="ssl">SSL/TLS</option>
            <option value="starttls">STARTTLS</option>
            <option value="none">不加密</option>
          </Select>
        </div>
        <Input value={conf.username} onChange={(e) => onChange({ ...conf, username: e.target.value.trim() })} placeholder="登录用户名（默认同邮箱）" />
      </div>
    </div>
  );
}

function ResultRow({ ok, text, label }: { ok: boolean; text: string; label: string }) {
  return (
    <div className="flex items-start gap-2">
      {ok ? <CircleCheck className="mt-0.5 h-4 w-4 shrink-0 text-success" /> : <CircleX className="mt-0.5 h-4 w-4 shrink-0 text-danger" />}
      <span className="shrink-0 font-medium">{label}</span>
      <span className={ok ? "text-fg-2" : "text-danger"}>{text}</span>
    </div>
  );
}
