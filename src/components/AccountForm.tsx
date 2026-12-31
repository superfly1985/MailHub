// 添加 / 编辑邮箱账号。国内主流服务商只要填邮箱和授权码，服务器地址自动带出来。

import { ArrowLeft, ChevronDown, CircleCheck, CircleX, LoaderCircle } from "lucide-react";
import { useRef, useState } from "react";

import {
  PasswordInput,
  SettingsField,
  SettingsInput,
  SettingsSelect,
} from "./settings-ui";
import { Button, Toggle } from "./ui";
import { api } from "../lib/api";
import { cn } from "../lib/cn";
import { usePresets } from "../lib/queries";
import { toastError } from "../lib/store";
import type { Account, AccountInput, AccountTestResult, Preset, Security, ServerConf } from "../lib/types";

interface FormErrors {
  email?: string;
  authCode?: string;
  custom?: string;
}

export function AccountForm({ account, onDone }: { account: Account | null; onDone: () => void }) {
  const presets = usePresets();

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
  const [errors, setErrors] = useState<FormErrors>({});
  const emailRef = useRef<HTMLInputElement>(null);
  const authRef = useRef<HTMLInputElement>(null);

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
    const next: FormErrors = {};
    if (!/^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(email.trim())) next.email = "邮箱地址格式不对";
    if (!account && !authCode.trim()) next.authCode = "请填写授权码";
    if (custom && (!imap.host.trim() || !smtp.host.trim())) next.custom = "自定义邮箱需要填写 IMAP 和 SMTP 服务器地址";
    if (next.email || next.authCode || next.custom) {
      setErrors(next);
      if (next.email) emailRef.current?.focus();
      else if (next.authCode) authRef.current?.focus();
      return;
    }
    setErrors({});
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
    <div className="@container px-5 pb-7">
      <div className="sticky top-0 z-10 -mx-5 flex items-center gap-2 border-b border-line/70 bg-surface/95 px-5 py-2 backdrop-blur">
        <Button size="lg" variant="ghost" onClick={onDone} className="-ml-2">
          <ArrowLeft className="h-4 w-4" />
          返回账号列表
        </Button>
        <span className="ml-auto pr-1 text-[0.857rem] text-fg-2">{account ? "编辑账号" : "添加邮箱"}</span>
      </div>

      <div className="space-y-3 pt-3">
        <div className="@container overflow-hidden rounded-[0.929rem] border border-line bg-panel shadow-[0_1px_2px_rgba(15,23,42,0.04)] dark:shadow-[0_1px_2px_rgba(0,0,0,0.18)]">
          <div className="px-4 pb-2 pt-3.5">
            <h3 className="text-[0.964rem] font-semibold leading-snug text-fg">邮箱信息</h3>
            <p className="mt-0.5 text-[0.857rem] leading-[1.55] text-fg-2">
              填写邮箱地址和授权码，服务器地址会按服务商自动带出。
            </p>
          </div>
          <div className="space-y-3.5 border-t border-line/70 px-4 py-4">
            <SettingsField
              id="account-email"
              label="邮箱地址"
              error={errors.email}
              hint={
                custom
                  ? "没识别出服务商，按自定义 IMAP/SMTP 处理"
                  : preset
                    ? `识别为：${preset.name}`
                    : undefined
              }
            >
              <SettingsInput
                id="account-email"
                inputRef={emailRef}
                value={email}
                error={errors.email}
                onChange={(e) => {
                  setEmail(e.target.value);
                  if (errors.email) setErrors((p) => ({ ...p, email: undefined }));
                  setTestResult(null);
                }}
                placeholder="name@163.com"
                autoComplete="email"
                autoFocus
              />
            </SettingsField>

            <SettingsField
              id="account-auth"
              label={account ? "授权码（不填就用已保存的）" : "授权码"}
              error={errors.authCode}
              hint={preset?.hint ?? "授权码不是登录密码，在邮箱网页版的设置里生成"}
            >
              <PasswordInput
                id="account-auth"
                inputRef={authRef}
                value={authCode}
                error={errors.authCode}
                onChange={(e) => {
                  setAuthCode(e.target.value);
                  if (errors.authCode) setErrors((p) => ({ ...p, authCode: undefined }));
                  setTestResult(null);
                }}
                placeholder={account ? "••••••••••••" : "在邮箱网页版的设置里开启 IMAP/SMTP 后生成"}
                autoComplete="new-password"
              />
            </SettingsField>

            <div className="grid grid-cols-1 gap-3 @min-[30rem]:grid-cols-2">
              <SettingsField id="account-display-name" label="发件署名" hint="收件人看到的名字，留空用邮箱">
                <SettingsInput
                  id="account-display-name"
                  value={displayName}
                  onChange={(e) => setDisplayName(e.target.value)}
                  placeholder="例如：张三"
                />
              </SettingsField>
              <SettingsField id="account-label" label="侧栏名称" hint="留空显示邮箱">
                <SettingsInput
                  id="account-label"
                  value={label}
                  onChange={(e) => setLabel(e.target.value)}
                  placeholder="工作 / 个人"
                />
              </SettingsField>
            </div>

            <SettingsField id="account-provider" label="服务商">
              <SettingsSelect
                id="account-provider"
                value={provider}
                onChange={(e) => {
                  setProvider(e.target.value);
                  setTestResult(null);
                }}
              >
                <option value="">自动识别{detected ? `（${detected.name}）` : ""}</option>
                {presets.data?.map((p) => (
                  <option key={p.id} value={p.id}>
                    {p.name}
                  </option>
                ))}
              </SettingsSelect>
            </SettingsField>
          </div>
        </div>

        {custom && (
          <div className="@container overflow-hidden rounded-[0.929rem] border border-line bg-panel shadow-[0_1px_2px_rgba(15,23,42,0.04)] dark:shadow-[0_1px_2px_rgba(0,0,0,0.18)]">
            <div className="px-4 pb-2 pt-3.5">
              <h3 className="text-[0.964rem] font-semibold leading-snug text-fg">服务器地址</h3>
            </div>
            <div className="space-y-3.5 border-t border-line/70 px-4 py-4">
              <div className="grid grid-cols-1 gap-4 @min-[30rem]:grid-cols-2">
                <ServerFields
                  title="IMAP（收信）"
                  conf={imap}
                  onChange={(c) => {
                    setImap(c);
                    if (errors.custom) setErrors((p) => ({ ...p, custom: undefined }));
                    setTestResult(null);
                  }}
                />
                <ServerFields
                  title="SMTP（发信）"
                  conf={smtp}
                  onChange={(c) => {
                    setSmtp(c);
                    if (errors.custom) setErrors((p) => ({ ...p, custom: undefined }));
                    setTestResult(null);
                  }}
                  defaultPort={{ ssl: 465, starttls: 587, none: 25 }}
                />
              </div>
              {errors.custom && (
                <div role="alert" className="text-[0.857rem] leading-[1.5] text-danger">
                  {errors.custom}
                </div>
              )}
            </div>
          </div>
        )}

        <div>
          <Button size="lg" variant="ghost" className="-ml-2" onClick={() => setShowAdvanced(!showAdvanced)}>
            <ChevronDown className={cn("h-4 w-4 transition-transform", showAdvanced && "rotate-180")} />
            {showAdvanced ? "收起高级设置" : "高级设置（证书校验、同步范围、检查频率）"}
          </Button>
          {showAdvanced && (
            <div className="@container mt-2 space-y-3.5 rounded-[0.929rem] border border-line bg-panel px-4 py-4">
              <SettingsField id="account-tls" label="证书校验">
                <SettingsSelect id="account-tls" value={tlsMode} onChange={(e) => setTlsMode(e.target.value)}>
                  <option value="">默认（网易系用兼容模式，其余严格校验）</option>
                  <option value="strict">严格校验</option>
                  <option value="compat">兼容模式（允许节点池证书主机名不完全匹配）</option>
                  <option value="insecure">不校验（仅限公司自签证书的服务器）</option>
                </SettingsSelect>
              </SettingsField>
              <div className="grid grid-cols-1 gap-3 @min-[30rem]:grid-cols-2">
                <SettingsField id="account-sync-days" label="首次同步范围" hint="只拉最近这些天的邮件头，更早的按需再取">
                  <SettingsSelect
                    id="account-sync-days"
                    value={String(initialDays)}
                    onChange={(e) => setInitialDays(Number(e.target.value))}
                  >
                    {[7, 30, 90, 180, 365, 1095].map((d) => (
                      <option key={d} value={d}>
                        最近 {d} 天
                      </option>
                    ))}
                  </SettingsSelect>
                </SettingsField>
                <SettingsField id="account-poll" label="检查新邮件间隔">
                  <SettingsSelect id="account-poll" value={String(poll)} onChange={(e) => setPoll(Number(e.target.value))}>
                    {[15, 30, 60, 180, 600].map((s) => (
                      <option key={s} value={s}>
                        每 {s < 60 ? `${s} 秒` : `${s / 60} 分钟`}
                      </option>
                    ))}
                  </SettingsSelect>
                </SettingsField>
              </div>
              <div className="space-y-1 border-t border-line/70 pt-2.5">
                <Toggle checked={idle} onChange={setIdle} label="优先用推送（IMAP IDLE）收新邮件" />
                <Toggle checked={enabled} onChange={setEnabled} label="启用这个账号" />
              </div>
            </div>
          )}
        </div>

        {testResult && (
          <div
            className={cn(
              "space-y-1.5 rounded-[0.929rem] border px-4 py-3 text-[0.857rem]",
              testResult.imap === null && testResult.smtp === null
                ? "border-success/45 bg-success/5"
                : "border-warning/45 bg-warning/5",
            )}
          >
            <ResultRow ok={testResult.imap === null} text={testResult.imap ?? "连接成功"} label="IMAP 收信" />
            <ResultRow ok={testResult.smtp === null} text={testResult.smtp ?? "连接成功"} label="SMTP 发信" />
            {testResult.hint && <div className="pt-0.5 leading-[1.55] text-fg-2">{testResult.hint}</div>}
          </div>
        )}

        <div className="flex flex-wrap items-center justify-end gap-1.5 pt-1">
          <Button
            size="lg"
            onClick={() => void test()}
            disabled={
              testing ||
              !email.trim() ||
              (!account && !authCode.trim()) ||
              (custom && (!imap.host.trim() || !smtp.host.trim()))
            }
          >
            {testing ? <LoaderCircle className="h-4 w-4 animate-spin-slow" /> : null}
            测试连接
          </Button>
          <Button size="lg" variant="ghost" onClick={onDone}>
            取消
          </Button>
          <Button size="lg" variant="primary" onClick={() => void save()} disabled={saving}>
            {saving ? "保存中…" : "保存"}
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
    <div className="space-y-2">
      <div className="text-[0.857rem] font-medium text-fg-2">{title}</div>
      <SettingsInput
        aria-label={`${title} 服务器地址`}
        value={conf.host}
        onChange={(e) => onChange({ ...conf, host: e.target.value.trim() })}
        placeholder="imap.example.com"
      />
      <div className="flex gap-2">
        <SettingsInput
          aria-label={`${title} 端口`}
          type="number"
          value={conf.port}
          onChange={(e) => onChange({ ...conf, port: Number(e.target.value) || 0 })}
          className="w-[5.5rem]"
          title="端口"
        />
        <SettingsSelect
          aria-label={`${title} 加密方式`}
          value={conf.security}
          onChange={(e) => {
            const security = e.target.value as Security;
            onChange({ ...conf, security, port: defaultPort[security] });
          }}
          className="flex-1"
        >
          <option value="ssl">SSL/TLS</option>
          <option value="starttls">STARTTLS</option>
          <option value="none">不加密</option>
        </SettingsSelect>
      </div>
      <SettingsInput
        aria-label={`${title} 登录用户名`}
        value={conf.username}
        onChange={(e) => onChange({ ...conf, username: e.target.value.trim() })}
        placeholder="登录用户名（默认同邮箱）"
      />
    </div>
  );
}

function ResultRow({ ok, text, label }: { ok: boolean; text: string; label: string }) {
  return (
    <div className="flex items-start gap-2">
      {ok ? (
        <CircleCheck className="mt-0.5 h-4 w-4 shrink-0 text-success" />
      ) : (
        <CircleX className="mt-0.5 h-4 w-4 shrink-0 text-danger" />
      )}
      <span className="shrink-0 font-medium text-fg">{label}</span>
      <span className={ok ? "text-fg-2" : "text-danger"}>{text}</span>
    </div>
  );
}
