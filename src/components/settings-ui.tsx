// 设置页共用的小组件：卡片、设置行、表单控件和子弹窗。
// 设置页的控件比主界面密，单独定尺寸（输入框 36px、按钮 36px、说明 12px），不改全局主界面控件。

import { ChevronDown, Eye, EyeOff, X } from "lucide-react";
import {
  useEffect,
  useId,
  useRef,
  useState,
  type ButtonHTMLAttributes,
  type InputHTMLAttributes,
  type ReactNode,
  type SelectHTMLAttributes,
} from "react";
import { createPortal } from "react-dom";

import { cn } from "../lib/cn";

const INPUT_CLASS =
  "h-[2.571rem] w-full rounded-[0.643rem] border border-line bg-white px-3 text-[0.929rem] text-fg outline-none transition-[border-color,box-shadow] duration-150 placeholder:text-fg-3 focus:border-accent focus:ring-[3px] focus:ring-accent/15 dark:bg-bg";

export function SettingCard({
  title,
  description,
  action,
  children,
  className,
  bodyClassName,
  id,
}: {
  title?: ReactNode;
  description?: ReactNode;
  action?: ReactNode;
  children: ReactNode;
  className?: string;
  bodyClassName?: string;
  id?: string;
}) {
  return (
    <section
      id={id}
      className={cn(
        "@container overflow-hidden rounded-[0.929rem] border border-line bg-panel shadow-[0_1px_2px_rgba(15,23,42,0.04)] dark:shadow-[0_1px_2px_rgba(0,0,0,0.18)]",
        className,
      )}
    >
      {title !== undefined && (
        <div className="flex items-start justify-between gap-3 px-4 pb-2.5 pt-3.5">
          <div className="min-w-0">
            <h3 className="text-[0.964rem] font-semibold leading-snug text-fg">{title}</h3>
            {description && <p className="mt-0.5 text-[0.857rem] leading-[1.55] text-fg-2">{description}</p>}
          </div>
          {action && <div className="flex shrink-0 items-center gap-1.5">{action}</div>}
        </div>
      )}
      <div className={cn("min-w-0", title !== undefined && "border-t border-line/70", bodyClassName)}>{children}</div>
    </section>
  );
}

/** 一行设置：左边标签和说明，右边控件；卡片变窄时自动改成上下排，横向不挤 */
export function SettingRow({
  label,
  description,
  labelFor,
  children,
  className,
}: {
  label: ReactNode;
  description?: ReactNode;
  labelFor?: string;
  children?: ReactNode;
  className?: string;
}) {
  return (
    <div
      className={cn(
        "flex flex-col gap-2 border-t border-line/70 px-4 py-3 first:border-t-0 @min-[23rem]:flex-row @min-[23rem]:items-center @min-[23rem]:justify-between @min-[23rem]:gap-4",
        className,
      )}
    >
      <div className="min-w-0">
        {labelFor ? (
          <label htmlFor={labelFor} className="block text-[0.929rem] font-medium leading-snug text-fg">
            {label}
          </label>
        ) : (
          <div className="text-[0.929rem] font-medium leading-snug text-fg">{label}</div>
        )}
        {description && <div className="mt-0.5 text-[0.857rem] leading-[1.55] text-fg-2">{description}</div>}
      </div>
      {children !== undefined && (
        <div className="flex min-w-0 shrink-0 flex-wrap items-center gap-1.5 @max-[23rem]:w-full @min-[23rem]:justify-end">
          {children}
        </div>
      )}
    </div>
  );
}

export function Segmented<T extends string>({
  label,
  value,
  options,
  onChange,
}: {
  label: string;
  value: T;
  options: { value: T; label: string }[];
  onChange: (v: T) => void;
}) {
  return (
    <div role="group" aria-label={label} className="inline-flex max-w-full flex-wrap gap-[0.143rem] rounded-[0.643rem] bg-surface-2 p-[0.214rem]">
      {options.map((o) => {
        const active = o.value === value;
        return (
          <button
            key={o.value}
            type="button"
            aria-pressed={active}
            onClick={() => onChange(o.value)}
            className={cn(
              "h-[2.286rem] whitespace-nowrap rounded-[0.5rem] px-2.5 text-[0.857rem] transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent/45",
              active
                ? "bg-white font-semibold text-fg shadow-[0_1px_2px_rgba(15,23,42,0.09)] dark:bg-bg"
                : "text-fg-2 hover:text-fg",
            )}
          >
            {o.label}
          </button>
        );
      })}
    </div>
  );
}

export function SettingsField({
  id,
  label,
  hint,
  error,
  children,
  className,
}: {
  id?: string;
  label: ReactNode;
  hint?: ReactNode;
  error?: string | null;
  children: ReactNode;
  className?: string;
}) {
  return (
    <div className={cn("min-w-0", className)}>
      <label htmlFor={id} className="mb-1.5 block text-[0.929rem] font-medium text-fg-2">
        {label}
      </label>
      {children}
      {error ? (
        <div role="alert" className="mt-1 text-[0.857rem] leading-[1.5] text-danger">
          {error}
        </div>
      ) : hint ? (
        <div className="mt-1 text-[0.857rem] leading-[1.5] text-fg-2">{hint}</div>
      ) : null}
    </div>
  );
}

export function SettingsInput({
  className,
  error,
  inputRef,
  ...props
}: InputHTMLAttributes<HTMLInputElement> & { error?: string | null; inputRef?: React.Ref<HTMLInputElement> }) {
  return (
    <input
      ref={inputRef}
      {...props}
      aria-invalid={error ? true : undefined}
      spellCheck={false}
      className={cn(
        INPUT_CLASS,
        "select-text",
        error && "border-danger focus:border-danger focus:ring-danger/15",
        className,
      )}
    />
  );
}

export function SettingsSelect({
  className,
  error,
  children,
  ...props
}: SelectHTMLAttributes<HTMLSelectElement> & { error?: string | null }) {
  return (
    <div className={cn("relative min-w-0", className)}>
      <select
        {...props}
        aria-invalid={error ? true : undefined}
        className={cn(INPUT_CLASS, "appearance-none pr-9", error && "border-danger focus:border-danger focus:ring-danger/15")}
      >
        {children}
      </select>
      <ChevronDown aria-hidden="true" className="pointer-events-none absolute right-2.5 top-1/2 h-4 w-4 -translate-y-1/2 text-fg-3" />
    </div>
  );
}

export function PasswordInput({
  className,
  error,
  inputRef,
  ...props
}: Omit<InputHTMLAttributes<HTMLInputElement>, "type"> & { error?: string | null; inputRef?: React.Ref<HTMLInputElement> }) {
  const [shown, setShown] = useState(false);
  return (
    <div className="relative">
      <SettingsInput inputRef={inputRef} {...props} error={error} type={shown ? "text" : "password"} className={cn("pr-11", className)} />
      <button
        type="button"
        aria-label={shown ? "隐藏密码" : "显示密码"}
        title={shown ? "隐藏密码" : "显示密码"}
        onClick={() => setShown((v) => !v)}
        className="absolute right-1 top-1/2 flex h-8 w-8 -translate-y-1/2 items-center justify-center rounded-[0.571rem] text-fg-3 transition-colors hover:bg-surface-2 hover:text-fg focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent/45"
      >
        {shown ? <EyeOff className="h-4 w-4" /> : <Eye className="h-4 w-4" />}
      </button>
    </div>
  );
}

export function Pill({
  children,
  tone = "neutral",
  dot,
  className,
}: {
  children: ReactNode;
  tone?: "neutral" | "success" | "danger" | "warning" | "accent";
  dot?: boolean;
  className?: string;
}) {
  const tones = {
    neutral: "bg-surface-2 text-fg-2",
    success: "bg-success/10 text-success",
    danger: "bg-danger/10 text-danger",
    warning: "bg-warning/10 text-warning",
    accent: "bg-accent-soft text-accent-fg",
  } as const;
  return (
    <span className={cn("inline-flex h-6 shrink-0 items-center gap-1.5 whitespace-nowrap rounded-full px-2.5 text-[0.857rem] font-medium", tones[tone], className)}>
      {dot && <span aria-hidden="true" className="h-1.5 w-1.5 rounded-full bg-current" />}
      {children}
    </span>
  );
}

/** 卡片右侧的图标操作按钮，保证 32px 以上点击区域 */
export function SettingsIconButton({
  label,
  danger,
  className,
  children,
  ...props
}: ButtonHTMLAttributes<HTMLButtonElement> & { label: string; danger?: boolean }) {
  return (
    <button
      type="button"
      aria-label={label}
      title={label}
      className={cn(
        "inline-flex h-9 w-9 shrink-0 items-center justify-center rounded-[0.571rem] text-fg-2 transition-colors hover:bg-surface-2 hover:text-fg focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent/45",
        danger && "text-danger hover:bg-danger/10 hover:text-danger",
        className,
      )}
      {...props}
    >
      {children}
    </button>
  );
}

/** 设置里的二级弹窗：圆角、焦点圈定、Esc 关闭、回车提交，和登录框保持同一套观感 */
export function SettingsDialog({
  title,
  description,
  onClose,
  onSubmit,
  footer,
  children,
  widthClass = "max-w-[30rem]",
}: {
  title: ReactNode;
  description?: ReactNode;
  onClose: () => void;
  onSubmit?: () => void;
  footer?: ReactNode;
  children: ReactNode;
  widthClass?: string;
}) {
  const titleId = useId();
  const panelRef = useRef<HTMLDivElement>(null);
  const closeRef = useRef(onClose);
  closeRef.current = onClose;
  // 在首次渲染时就记下触发元素：子控件 autoFocus 会在 effect 之前把焦点拿走
  const previousRef = useRef<HTMLElement | null>(
    typeof document !== "undefined" && document.activeElement instanceof HTMLElement ? document.activeElement : null,
  );

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.isComposing) return;
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        closeRef.current();
        return;
      }
      if (e.key !== "Tab") return;
      const root = panelRef.current;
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
    return () => {
      window.removeEventListener("keydown", onKey);
      previousRef.current?.focus();
    };
  }, []);

  return createPortal(
    <div
      className="animate-rise fixed inset-0 z-[55] flex items-center justify-center bg-black/45 p-4"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <div
        ref={panelRef}
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        data-settings-child-dialog="true"
        tabIndex={-1}
        className={cn(
          "animate-pop flex max-h-[calc(100vh_-_2rem)] w-full flex-col overflow-hidden rounded-[1.143rem] border border-line bg-surface text-fg shadow-[0_24px_64px_rgba(15,23,42,0.22),0_2px_8px_rgba(15,23,42,0.08)] outline-none dark:shadow-[0_24px_64px_rgba(0,0,0,0.5),0_2px_8px_rgba(0,0,0,0.35)]",
          widthClass,
        )}
      >
        <div className="flex shrink-0 items-start justify-between gap-3 px-5 pb-3 pt-5">
          <div className="min-w-0 pr-6">
            <h2 id={titleId} className="text-[1.214rem] font-semibold leading-[1.35] tracking-[0.1px]">
              {title}
            </h2>
            {description && <p className="mt-1 text-[0.929rem] leading-[1.6] text-fg-2">{description}</p>}
          </div>
          <button
            type="button"
            aria-label="关闭"
            title="关闭"
            onClick={onClose}
            className="relative -mr-1 -mt-1 flex h-9 w-9 shrink-0 items-center justify-center rounded-[0.571rem] text-fg-3 transition-colors hover:bg-surface-2 hover:text-fg focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent/45"
          >
            <X className="h-4 w-4" />
          </button>
        </div>
        <form
          noValidate
          className="flex min-h-0 flex-1 flex-col"
          onSubmit={(e) => {
            e.preventDefault();
            onSubmit?.();
          }}
        >
          <div className="@container min-h-0 flex-1 overflow-y-auto px-5 pb-4">{children}</div>
          {footer && (
            <div className="flex shrink-0 flex-wrap items-center justify-end gap-2 border-t border-line px-5 py-3.5">{footer}</div>
          )}
        </form>
      </div>
    </div>,
    document.body,
  );
}
