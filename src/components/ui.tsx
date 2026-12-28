// 基础控件：按钮、输入框、对话框、开关、提示条。

import { X } from "lucide-react";
import {
  type ButtonHTMLAttributes,
  type InputHTMLAttributes,
  type ReactNode,
  type SelectHTMLAttributes,
  type TextareaHTMLAttributes,
  useEffect,
} from "react";
import { createPortal } from "react-dom";

import { cn } from "../lib/cn";
import { useUi } from "../lib/store";

// ---------- 按钮 ----------

type ButtonVariant = "primary" | "secondary" | "ghost" | "danger";
type ButtonSize = "sm" | "md";

const BUTTON_VARIANT: Record<ButtonVariant, string> = {
  primary: "bg-accent text-white hover:bg-accent-hover shadow-sm",
  secondary: "border border-line bg-surface hover:bg-surface-2",
  ghost: "hover:bg-surface-2",
  danger: "text-danger hover:bg-danger/10",
};

const BUTTON_SIZE: Record<ButtonSize, string> = {
  sm: "h-7 gap-1 px-2.5 text-[0.929rem]",
  md: "h-8 gap-1.5 px-3 text-sm",
};

export interface ButtonProps extends ButtonHTMLAttributes<HTMLButtonElement> {
  variant?: ButtonVariant;
  size?: ButtonSize;
}

export function Button({ variant = "secondary", size = "md", className, type, ...props }: ButtonProps) {
  return (
    <button
      type={type ?? "button"}
      className={cn(
        "inline-flex shrink-0 select-none items-center justify-center whitespace-nowrap rounded-md font-medium transition-colors duration-100 active:scale-[0.98] disabled:active:scale-100",
        BUTTON_VARIANT[variant],
        BUTTON_SIZE[size],
        className,
      )}
      {...props}
    />
  );
}

export function IconButton({
  label,
  active,
  size = "md",
  className,
  children,
  ...props
}: ButtonHTMLAttributes<HTMLButtonElement> & { label: string; active?: boolean; size?: ButtonSize }) {
  return (
    <button
      type="button"
      title={label}
      aria-label={label}
      className={cn(
        "inline-flex shrink-0 items-center justify-center rounded-md text-fg-2 transition-colors duration-100 hover:bg-surface-2 hover:text-fg active:scale-95",
        size === "sm" ? "h-7 w-7" : "h-8 w-8",
        active && "bg-accent-soft text-accent-fg hover:bg-accent-soft hover:text-accent-fg",
        className,
      )}
      {...props}
    >
      {children}
    </button>
  );
}

// ---------- 表单 ----------

const FIELD =
  "h-8 w-full rounded-md border border-line bg-surface px-2.5 text-sm outline-none transition-colors placeholder:text-fg-3 focus:border-accent focus:ring-2 focus:ring-accent/20";

export function Input({ className, ...props }: InputHTMLAttributes<HTMLInputElement>) {
  return <input className={cn(FIELD, "select-text", className)} spellCheck={false} {...props} />;
}

export function Textarea({ className, ...props }: TextareaHTMLAttributes<HTMLTextAreaElement>) {
  return (
    <textarea
      className={cn(FIELD, "h-auto min-h-20 resize-y py-1.5 leading-relaxed", className)}
      spellCheck={false}
      {...props}
    />
  );
}

export function Select({ className, children, ...props }: SelectHTMLAttributes<HTMLSelectElement>) {
  return (
    <div className="relative">
      <select className={cn(FIELD, "appearance-none pr-8", className)} {...props}>
        {children}
      </select>
      <svg
        className="pointer-events-none absolute right-2.5 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-fg-3"
        viewBox="0 0 16 16"
        fill="none"
        stroke="currentColor"
        strokeWidth="1.5"
      >
        <path d="M4 6l4 4 4-4" strokeLinecap="round" strokeLinejoin="round" />
      </svg>
    </div>
  );
}

export function Field({ label, hint, children, className }: { label: string; hint?: ReactNode; children: ReactNode; className?: string }) {
  return (
    <label className={cn("block", className)}>
      <span className="mb-1.5 block text-[0.929rem] text-fg-2">{label}</span>
      {children}
      {hint && <span className="mt-1.5 block text-xs leading-relaxed text-fg-3">{hint}</span>}
    </label>
  );
}

/** 开关 */
export function Toggle({ checked, onChange, label, disabled }: { checked: boolean; onChange: (v: boolean) => void; label?: string; disabled?: boolean }) {
  const control = (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      disabled={disabled}
      onClick={() => onChange(!checked)}
      className={cn(
        "relative h-5 w-9 shrink-0 rounded-full transition-colors duration-150",
        checked ? "bg-accent" : "bg-fg-3/40",
      )}
    >
      <span
        className={cn(
          // 圆点比轨道小一圈、四周留边，加细描边——顶满轨道的白色大圆不好看
          "absolute top-[3px] h-3.5 w-3.5 rounded-full bg-white shadow-sm ring-1 ring-black/10 transition-all duration-200 dark:ring-white/10",
          checked ? "left-[19px]" : "left-[3px]",
        )}
      />
    </button>
  );
  if (!label) return control;
  return (
    <label className="flex cursor-pointer items-center justify-between gap-4 py-1.5">
      <span className="text-sm">{label}</span>
      {control}
    </label>
  );
}

export function Checkbox({
  checked,
  onChange,
  label,
  ariaLabel,
  title,
}: {
  checked: boolean;
  onChange: (v: boolean) => void;
  label?: ReactNode;
  ariaLabel?: string;
  title?: string;
}) {
  const box = (
    <button
      type="button"
      role="checkbox"
      aria-checked={checked}
      aria-label={ariaLabel}
      title={title}
      onClick={() => onChange(!checked)}
      className={cn(
        "flex h-4 w-4 shrink-0 items-center justify-center rounded border transition-colors",
        checked ? "border-accent bg-accent text-white" : "border-fg-3/60 bg-surface hover:border-accent",
      )}
    >
      {checked && (
        <svg viewBox="0 0 16 16" className="h-3 w-3" fill="none" stroke="currentColor" strokeWidth="2.2">
          <path d="M3.5 8.5l3 3 6-6.5" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
      )}
    </button>
  );
  if (!label) return box;
  return (
    <label className="flex cursor-pointer items-center gap-2 text-sm">
      {box}
      {label}
    </label>
  );
}

// ---------- 对话框 ----------

export function Modal({
  open,
  onClose,
  title,
  children,
  footer,
  width = "max-w-2xl",
  className,
}: {
  open: boolean;
  onClose: () => void;
  title?: ReactNode;
  children: ReactNode;
  footer?: ReactNode;
  width?: string;
  className?: string;
}) {
  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !e.isComposing) onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open, onClose]);

  if (!open) return null;
  return createPortal(
    <div
      className="animate-rise fixed inset-0 z-50 flex items-center justify-center bg-black/45 p-8"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <div
        role="dialog"
        aria-modal="true"
        className={cn(
          "animate-pop flex max-h-full w-full flex-col overflow-hidden rounded-xl border border-line bg-surface shadow-2xl",
          width,
          className,
        )}
      >
        {title !== undefined && (
          <div className="flex h-12 shrink-0 items-center justify-between border-b border-line px-5">
            <div className="text-[1.071rem] font-semibold">{title}</div>
            <IconButton label="关闭" onClick={onClose}>
              <X className="h-4 w-4" />
            </IconButton>
          </div>
        )}
        <div className="min-h-0 flex-1 overflow-y-auto">{children}</div>
        {footer && <div className="flex h-14 shrink-0 items-center justify-end gap-2 border-t border-line px-5">{footer}</div>}
      </div>
    </div>,
    document.body,
  );
}

// ---------- 状态提示 ----------

export function EmptyState({ icon, title, hint, action }: { icon?: ReactNode; title: string; hint?: ReactNode; action?: ReactNode }) {
  return (
    <div className="flex h-full flex-col items-center justify-center gap-2 px-8 text-center">
      {icon && <div className="mb-1 text-fg-3 [&>svg]:h-10 [&>svg]:w-10">{icon}</div>}
      <div className="text-[1.071rem] font-medium text-fg-2">{title}</div>
      {hint && <div className="max-w-sm text-[0.929rem] leading-relaxed text-fg-3">{hint}</div>}
      {action && <div className="mt-3">{action}</div>}
    </div>
  );
}

export function Spinner({ className }: { className?: string }) {
  return (
    <svg className={cn("animate-spin-slow h-4 w-4", className)} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.5">
      <path d="M12 3a9 9 0 1 0 9 9" strokeLinecap="round" />
    </svg>
  );
}

const TOAST_STYLE = {
  info: "border-accent/40",
  success: "border-success/50",
  warning: "border-warning/50",
  error: "border-danger/50",
} as const;

/** 右下角的提示条 */
export function Toasts() {
  const toasts = useUi((s) => s.toasts);
  const dismiss = useUi((s) => s.dismissToast);
  return createPortal(
    <div className="pointer-events-none fixed bottom-4 right-4 z-[60] flex w-80 flex-col gap-2">
      {toasts.map((t) => (
        <div
          key={t.id}
          className={cn(
            "animate-rise pointer-events-auto flex items-start gap-3 rounded-lg border-l-4 border border-line bg-surface px-3.5 py-2.5 shadow-lg",
            TOAST_STYLE[t.kind],
          )}
          onClick={() => dismiss(t.id)}
        >
          <div className="min-w-0 flex-1">
            <div className="truncate text-sm font-medium">{t.text}</div>
            {t.detail && <div className="mt-0.5 line-clamp-2 text-[0.929rem] leading-snug text-fg-2">{t.detail}</div>}
            {t.action && (
              <button
                type="button"
                onClick={(e) => {
                  e.stopPropagation();
                  t.action!.run();
                }}
                className="mt-1 rounded px-1.5 py-0.5 text-xs font-medium text-accent-fg hover:bg-accent-soft"
              >
                {t.action.label}
              </button>
            )}
          </div>
          <button
            type="button"
            aria-label="关闭提示"
            onClick={() => dismiss(t.id)}
            className="shrink-0 rounded p-0.5 text-fg-3 hover:bg-surface-2 hover:text-fg"
          >
            <X className="h-3.5 w-3.5" />
          </button>
        </div>
      ))}
    </div>,
    document.body,
  );
}

/** 一行里放标签和一段可选中复制的文字 */
export function CopyBox({ label, text }: { label: string; text: string }) {
  const pushToast = useUi((s) => s.pushToast);
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(text);
      pushToast({ kind: "success", text: "已复制" });
    } catch {
      pushToast({ kind: "error", text: "复制失败", detail: "请手动选中复制" });
    }
  };
  return (
    <div className="rounded-lg border border-line bg-surface-2/60 p-3">
      <div className="mb-2 flex items-center justify-between">
        <span className="text-[0.929rem] text-fg-2">{label}</span>
        <Button size="sm" variant="ghost" onClick={copy}>
          复制
        </Button>
      </div>
      <pre className="select-text max-h-56 overflow-auto whitespace-pre-wrap break-all font-mono text-[0.893rem] leading-relaxed">{text}</pre>
    </div>
  );
}
