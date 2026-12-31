// 云端账号的登录 / 注册卡片：设置里的"云端账号"页和首次启动引导（Welcome）共用。
// 两个入口共用一张卡片，顶部页签切换登录 / 注册；回车可直接提交。

import { useQueryClient } from "@tanstack/react-query";
import { ask } from "@tauri-apps/plugin-dialog";
import { CircleCheck, CircleX, Eye, EyeOff, Lock, Mail, ShieldCheck, User, X } from "lucide-react";
import { useEffect, useRef, useState, type InputHTMLAttributes, type ReactNode, type Ref } from "react";
import { createPortal } from "react-dom";

import { Spinner } from "./ui";
import { api } from "../lib/api";
import { cn } from "../lib/cn";
import { errorText, toastError, useUi } from "../lib/store";
import type { OnlineRegisterResult } from "../lib/types";

type AuthMode = "login" | "register";

interface FieldErrors {
  username?: string;
  password?: string;
  repeat?: string;
}

/** 注册：用户名 + 密码（加密用），成功后自动传第一份备份 */
export function CloudRegisterModal({
  inviteRequired = false,
  onClose,
  onDone,
}: {
  inviteRequired?: boolean;
  onClose: () => void;
  onDone: () => void;
}) {
  return (
    <CloudAuthModal
      initialMode="register"
      defaultUsername=""
      inviteRequired={inviteRequired}
      onClose={onClose}
      onDone={onDone}
    />
  );
}

/** 登录已有账号（换电脑 / 会话过期）。成功后问一句要不要立刻恢复 */
export function CloudLoginModal({
  defaultUsername,
  inviteRequired = false,
  onClose,
  onDone,
}: {
  defaultUsername: string;
  inviteRequired?: boolean;
  onClose: () => void;
  onDone: () => void;
}) {
  return (
    <CloudAuthModal
      initialMode="login"
      defaultUsername={defaultUsername}
      inviteRequired={inviteRequired}
      onClose={onClose}
      onDone={onDone}
    />
  );
}

function CloudAuthModal({
  initialMode,
  defaultUsername,
  inviteRequired,
  onClose,
  onDone,
}: {
  initialMode: AuthMode;
  defaultUsername: string;
  inviteRequired: boolean;
  onClose: () => void;
  onDone: () => void;
}) {
  const qc = useQueryClient();
  const pushToast = useUi((s) => s.pushToast);
  const [mode, setMode] = useState<AuthMode>(initialMode);
  const [username, setUsername] = useState(defaultUsername);
  const [password, setPassword] = useState("");
  const [repeat, setRepeat] = useState("");
  const [invite, setInvite] = useState("");
  const [showPassword, setShowPassword] = useState(false);
  const [showRepeat, setShowRepeat] = useState(false);
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<OnlineRegisterResult | null>(null);
  const [errors, setErrors] = useState<FieldErrors>({});
  const [formError, setFormError] = useState<string | null>(null);
  const usernameRef = useRef<HTMLInputElement>(null);
  const passwordRef = useRef<HTMLInputElement>(null);
  const repeatRef = useRef<HTMLInputElement>(null);

  const clearError = (field: keyof FieldErrors) => {
    setErrors((prev) => (prev[field] ? { ...prev, [field]: undefined } : prev));
    setFormError(null);
  };

  const switchMode = (next: AuthMode) => {
    if (next === mode || busy) return;
    setMode(next);
    setErrors({});
    setFormError(null);
    setPassword("");
    setRepeat("");
    setInvite("");
    setShowPassword(false);
    setShowRepeat(false);
  };

  const submit = async () => {
    if (busy) return;
    const name = username.trim();
    const next: FieldErrors = {};
    if (mode === "login") {
      if (!name) next.username = "请填写用户名";
      if (!password) next.password = "请填写密码";
    } else {
      if (name.length < 2) next.username = "用户名至少 2 位（字母、数字和 . _ - @）";
      if (password.length < 6) next.password = "密码至少 6 位，它保护着你的授权码";
      if (password !== repeat) next.repeat = "两次输入的密码不一样";
    }
    if (next.username || next.password || next.repeat) {
      setErrors(next);
      setFormError(null);
      if (next.username) usernameRef.current?.focus();
      else if (next.password) passwordRef.current?.focus();
      else repeatRef.current?.focus();
      return;
    }

    setErrors({});
    setFormError(null);
    setBusy(true);
    if (mode === "login") {
      let loggedIn = false;
      try {
        await api.onlineLogin(name, password);
        loggedIn = true;
      } catch (e) {
        setFormError(errorText(e));
      } finally {
        setBusy(false);
      }
      if (!loggedIn) return;
      onDone();
      pushToast({ kind: "success", text: `已登录 ${name}，之后改动自动同步` });
      try {
        const yes = await ask("要现在把服务器上的备份恢复到这台电脑吗？两边的数据会合并，不会互相覆盖。", {
          title: "同步云端数据",
          okLabel: "恢复",
          cancelLabel: "先不用",
        });
        if (yes) {
          const r = await api.onlineRestore(password);
          await qc.invalidateQueries({ queryKey: ["accounts"] });
          await qc.invalidateQueries({ queryKey: ["settings"] });
          pushToast({
            kind: "success",
            text: `恢复完成：账号 ${r.accounts} 个，新联系人 ${r.contacts_new} 位，邮件组新建 ${r.groups_new} 个`,
          });
        }
      } catch (e) {
        toastError(e);
      }
      return;
    }

    try {
      const r = await api.onlineRegister(name, password, invite.trim() || undefined);
      setResult(r);
    } catch (e) {
      setFormError(errorText(e));
    } finally {
      setBusy(false);
    }
  };

  if (result) {
    return (
      <AuthFrame label="注册成功" onClose={onDone}>
        <div className="text-center">
          <div className="mx-auto mb-[0.929rem] flex h-[3.286rem] w-[3.286rem] items-center justify-center rounded-[0.929rem] bg-success/10 text-success">
            <CircleCheck className="h-[1.643rem] w-[1.643rem]" />
          </div>
          <h1 className="text-[1.5rem] font-semibold leading-[1.3] tracking-[0.2px] text-fg">注册成功</h1>
          <p className="mt-[0.571rem] text-[0.929rem] leading-[1.65] text-fg-2 text-balance">
            云端账号 <b className="font-semibold text-fg">{result.username}</b> 已创建。以后换电脑，用这个用户名和密码登录就能同步回来。
          </p>
        </div>
        <div className="mt-[1.143rem] flex items-start gap-2 rounded-[0.714rem] border border-line bg-surface-2/50 px-[0.929rem] py-[0.714rem] text-left text-[0.929rem] leading-relaxed">
          {result.upload?.version ? (
            <>
              <CircleCheck className="mt-0.5 h-4 w-4 shrink-0 text-success" />
              <span className="text-fg-2">第一份备份已上传（v{result.upload.version}）。</span>
            </>
          ) : (
            <>
              <CircleX className="mt-0.5 h-4 w-4 shrink-0 text-danger" />
              <span className="text-danger">
                第一份备份暂时没传上去：{result.upload?.error}（稍后会自动重试）。
              </span>
            </>
          )}
        </div>
        <div className="mt-[0.857rem] text-[0.857rem] leading-relaxed text-fg-3">密码请记牢：它加密着云端备份，忘了就解不开了。</div>
        <button
          type="button"
          autoFocus
          onClick={onDone}
          className="mt-[1.286rem] h-[3rem] w-full rounded-[0.714rem] bg-accent px-4 text-[1rem] font-semibold text-white transition-[background-color,transform] duration-150 hover:bg-accent-hover active:scale-[0.99]"
        >
          完成
        </button>
        <div className="mt-[1rem] flex items-center justify-center gap-[0.429rem] border-t border-line pt-[0.857rem] text-center text-[0.857rem] text-fg-3">
          <ShieldCheck className="h-4 w-4 shrink-0" />
          <span>密码只在本机加密，服务器只保存密文</span>
        </div>
      </AuthFrame>
    );
  }

  return (
    <AuthFrame label={mode === "login" ? "登录云端账号" : "注册云端账号"} onClose={onClose}>
      <div className="text-center">
        <div className="mx-auto mb-[0.929rem] flex h-[3.286rem] w-[3.286rem] items-center justify-center rounded-[0.929rem] bg-accent-soft text-accent-fg">
          <Mail className="h-[1.643rem] w-[1.643rem]" />
        </div>
        <h1 className="text-[1.5rem] font-semibold leading-[1.3] tracking-[0.2px] text-fg">
          {mode === "login" ? "登录云端账号" : "注册云端账号"}
        </h1>
        <p className="mt-[0.571rem] text-[0.929rem] leading-[1.65] text-fg-2 text-balance">
          {mode === "login"
            ? "使用注册时的用户名和密码，接入同一份云端备份。"
            : "创建一份加密云端备份，换电脑也能找回账号和通讯录。"}
        </p>
      </div>

      <div
        role="tablist"
        aria-label="云端账号操作"
        className="mt-[1.429rem] flex w-full gap-[0.214rem] rounded-[0.714rem] bg-surface-2 p-[0.214rem]"
      >
        {(["login", "register"] as const).map((m) => (
          <button
            key={m}
            type="button"
            role="tab"
            aria-selected={mode === m}
            disabled={busy}
            onClick={() => switchMode(m)}
            className={cn(
              "h-[2.429rem] flex-1 rounded-[0.571rem] text-[0.929rem] transition-colors",
              mode === m
                ? "bg-white font-semibold text-fg shadow-[0_1px_3px_rgba(15,23,42,0.10)] dark:bg-bg"
                : "font-medium text-fg-2 hover:text-fg",
            )}
          >
            {m === "login" ? "登录" : "注册"}
          </button>
        ))}
      </div>

      <form
        noValidate
        className="mt-[1.286rem]"
        onSubmit={(e) => {
          e.preventDefault();
          void submit();
        }}
        onKeyDown={(e) => {
          // 中文输入法里回车是上屏，不能当提交
          if (e.key === "Enter" && (e.nativeEvent.isComposing || e.keyCode === 229)) e.preventDefault();
        }}
      >
        <AuthInput
          label="用户名"
          name="username"
          icon={<User />}
          inputRef={usernameRef}
          value={username}
          onChange={(e) => {
            setUsername(e.target.value);
            clearError("username");
          }}
          error={errors.username}
          hint={mode === "register" ? "2-32 位，字母、数字和 . _ - @" : undefined}
          autoFocus
          autoComplete="username"
        />
        <AuthInput
          label="密码"
          name="password"
          icon={<Lock />}
          inputRef={passwordRef}
          type={showPassword ? "text" : "password"}
          value={password}
          onChange={(e) => {
            setPassword(e.target.value);
            clearError("password");
          }}
          error={errors.password}
          hint={mode === "register" ? "至少 6 位；密码只在本机参与加密，请记牢" : undefined}
          autoComplete={mode === "login" ? "current-password" : "new-password"}
          right={
            <PasswordToggle shown={showPassword} onToggle={() => setShowPassword((v) => !v)} />
          }
        />
        {mode === "register" && (
          <AuthInput
            label="确认密码"
            name="repeat"
            icon={<Lock />}
            inputRef={repeatRef}
            type={showRepeat ? "text" : "password"}
            value={repeat}
            onChange={(e) => {
              setRepeat(e.target.value);
              clearError("repeat");
            }}
            error={errors.repeat}
            autoComplete="new-password"
            right={<PasswordToggle shown={showRepeat} onToggle={() => setShowRepeat((v) => !v)} />}
          />
        )}
        {mode === "register" && inviteRequired && (
          <AuthInput
            label="邀请码"
            name="invite"
            hint="这个备份服务开启了邀请制，向管理员要一个邀请码"
            icon={<ShieldCheck />}
            value={invite}
            onChange={(e) => {
              setInvite(e.target.value);
              setFormError(null);
            }}
            autoComplete="off"
          />
        )}

        {formError && (
          <div
            role="alert"
            className="mt-[0.857rem] rounded-[0.714rem] border border-danger/25 bg-danger/5 px-[0.714rem] py-[0.571rem] text-[0.929rem] leading-relaxed text-danger"
          >
            {formError}
          </div>
        )}

        <button
          type="submit"
          disabled={busy}
          className="mt-[1.286rem] inline-flex h-[3rem] w-full items-center justify-center gap-2 rounded-[0.714rem] bg-accent px-4 text-[1rem] font-semibold text-white transition-[background-color,transform] duration-150 hover:bg-accent-hover active:scale-[0.99] disabled:active:scale-100"
        >
          {busy && <Spinner className="h-4 w-4" />}
          {busy ? (mode === "login" ? "登录中…" : "注册中…") : mode === "login" ? "登录" : "注册并开始备份"}
        </button>
        <div className="mt-[0.643rem] flex items-center justify-center gap-[0.429rem] text-[0.857rem] text-fg-3">
          <kbd className="rounded-[0.357rem] border border-line bg-surface-2 px-[0.429rem] py-px font-mono text-[0.786rem] leading-[1.5] text-fg-2">
            Enter
          </kbd>
          <span>{mode === "login" ? "按回车直接登录" : "按回车直接注册"}</span>
        </div>
      </form>

      <div className="mt-[1rem] flex items-center justify-center gap-[0.429rem] border-t border-line pt-[0.857rem] text-center text-[0.857rem] text-fg-3">
        <ShieldCheck className="h-4 w-4 shrink-0" />
        <span>密码只在本机加密，服务器只保存密文</span>
      </div>
    </AuthFrame>
  );
}

function AuthFrame({ label, onClose, children }: { label: string; onClose: () => void; children: ReactNode }) {
  const cardRef = useRef<HTMLDivElement>(null);
  const closeRef = useRef(onClose);
  closeRef.current = onClose;

  useEffect(() => {
    const previous = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    const onKey = (e: KeyboardEvent) => {
      if (e.isComposing) return;
      if (e.key === "Escape") {
        e.preventDefault();
        closeRef.current();
        return;
      }
      if (e.key !== "Tab") return;
      const root = cardRef.current;
      if (!root) return;
      const focusable = Array.from(
        root.querySelectorAll<HTMLElement>(
          'button:not([disabled]), input:not([disabled]), a[href], [tabindex]:not([tabindex="-1"])',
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
    return () => {
      window.removeEventListener("keydown", onKey);
      previous?.focus();
    };
  }, []);

  return createPortal(
    <div
      className="animate-rise fixed inset-0 z-50 flex items-center justify-center bg-black/45 p-6"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <div
        ref={cardRef}
        role="dialog"
        aria-modal="true"
        aria-label={label}
        className="animate-pop relative max-h-full w-[28.857rem] max-w-[calc(100vw-2rem)] overflow-y-auto rounded-[1.143rem] border border-line bg-surface px-[2.143rem] pb-[1.429rem] pt-[1.857rem] text-fg shadow-[0_24px_64px_rgba(15,23,42,0.22),0_2px_8px_rgba(15,23,42,0.08)] dark:shadow-[0_24px_64px_rgba(0,0,0,0.5),0_2px_8px_rgba(0,0,0,0.35)]"
      >
        <button
          type="button"
          aria-label="关闭"
          onClick={onClose}
          className="absolute right-[1rem] top-[1rem] flex h-[2.286rem] w-[2.286rem] items-center justify-center rounded-[0.571rem] text-fg-3 transition-colors hover:bg-surface-2 hover:text-fg"
        >
          <X className="h-[1.214rem] w-[1.214rem]" />
        </button>
        {children}
      </div>
    </div>,
    document.body,
  );
}

function AuthInput({
  label,
  icon,
  inputRef,
  error,
  hint,
  right,
  className,
  ...props
}: InputHTMLAttributes<HTMLInputElement> & {
  label: string;
  icon: ReactNode;
  inputRef?: Ref<HTMLInputElement>;
  error?: string;
  hint?: string;
  right?: ReactNode;
}) {
  return (
    <label className={cn("mt-[0.857rem] block first:mt-0", className)}>
      <span className="mb-[0.429rem] block text-[0.929rem] font-medium text-fg-2">{label}</span>
      <span className="group relative block">
        <span
          aria-hidden="true"
          className={cn(
            "pointer-events-none absolute left-3 top-1/2 flex -translate-y-1/2 [&>svg]:h-[1.143rem] [&>svg]:w-[1.143rem]",
            error ? "text-danger" : "text-fg-3 group-focus-within:text-accent",
          )}
        >
          {icon}
        </span>
        <input
          ref={inputRef}
          {...props}
          aria-invalid={error ? true : undefined}
          spellCheck={false}
          className={cn(
            "h-[3rem] w-full rounded-[0.714rem] border bg-white pl-[2.643rem] text-[1rem] text-fg outline-none transition-[border-color,box-shadow] duration-150 placeholder:text-fg-3 focus:ring-[3px] dark:bg-bg",
            right ? "pr-[2.857rem]" : "pr-[0.857rem]",
            error
              ? "border-danger focus:border-danger focus:ring-danger/15"
              : "border-line focus:border-accent focus:ring-accent/15",
          )}
        />
        {right && <span className="absolute right-[0.5rem] top-1/2 flex -translate-y-1/2">{right}</span>}
      </span>
      {error ? (
        <span className="mt-[0.357rem] block text-[0.857rem] leading-[1.5] text-danger">{error}</span>
      ) : hint ? (
        <span className="mt-[0.357rem] block text-[0.857rem] leading-[1.5] text-fg-3">{hint}</span>
      ) : null}
    </label>
  );
}

function PasswordToggle({ shown, onToggle }: { shown: boolean; onToggle: () => void }) {
  return (
    <button
      type="button"
      aria-label={shown ? "隐藏密码" : "显示密码"}
      onClick={onToggle}
      className="flex h-[2.143rem] w-[2.143rem] items-center justify-center rounded-[0.5rem] text-fg-3 transition-colors hover:bg-surface-2 hover:text-fg-2"
    >
      {shown ? <EyeOff className="h-[1.143rem] w-[1.143rem]" /> : <Eye className="h-[1.143rem] w-[1.143rem]" />}
    </button>
  );
}
