// 首次启动引导：还没有任何邮箱账号、用户打开主窗口时出现。
// 只给三条开始路径：注册云端账号、登录已有账号、不连服务器直接本地使用；
// 每条只写一句区别，技术细节留到设置里。

import { ChevronRight, CloudUpload, LogIn, Monitor, X } from "lucide-react";
import { useEffect, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";

import { CloudLoginModal, CloudRegisterModal } from "./CloudAuth";
import { api } from "../lib/api";
import { cn } from "../lib/cn";
import type { OnlineStatus } from "../lib/types";

export function Welcome({ open, onClose }: { open: boolean; onClose: () => void }) {
  const [dialog, setDialog] = useState<"register" | "login" | null>(null);
  const [status, setStatus] = useState<OnlineStatus | null>(null);

  const start = (kind: "register" | "login") => {
    void api
      .onlineStatus()
      .then((s) => setStatus(s))
      .catch(() => setStatus(null))
      .finally(() => setDialog(kind));
  };

  if (!open) return null;

  return (
    <>
      {dialog === null && (
        <WelcomeFrame onClose={onClose}>
          <h2 className="text-[1.571rem] font-semibold leading-[1.3] tracking-[0.2px]">欢迎使用 MailHub</h2>
          <p className="mt-[0.5rem] text-[1rem] leading-[1.55] text-fg-2">选择一种方式开始，之后可在设置里随时更改。</p>

          <div className="mt-[1.571rem] flex flex-col gap-[0.714rem]">
            <Choice
              primary
              icon={<CloudUpload />}
              title="注册云端账号"
              desc="第一次使用，想换电脑或重装后也能找回数据。会加密备份账号、通讯录、规则和设置。"
              onClick={() => start("register")}
            />
            <Choice
              icon={<LogIn />}
              title="登录已有账号"
              desc="已在别的电脑用过 MailHub。登录后，云端备份会合并到这台电脑。"
              onClick={() => start("login")}
            />
            <Choice
              icon={<Monitor />}
              title="直接本地使用"
              desc="不连接备份服务器。邮件、账号和通讯录只保存在这台电脑，之后随时可以再开启云端备份。"
              onClick={onClose}
            />
          </div>
        </WelcomeFrame>
      )}
      {dialog === "register" && (
        <CloudRegisterModal
          inviteRequired={status?.invite_required === true}
          onClose={() => setDialog(null)}
          onDone={() => {
            setDialog(null);
            onClose();
          }}
        />
      )}
      {dialog === "login" && (
        <CloudLoginModal
          defaultUsername={status?.username ?? ""}
          inviteRequired={status?.invite_required === true}
          onClose={() => setDialog(null)}
          onDone={() => {
            setDialog(null);
            onClose();
          }}
        />
      )}
    </>
  );
}

function Choice({
  icon,
  title,
  desc,
  primary = false,
  onClick,
}: {
  icon: ReactNode;
  title: string;
  desc: string;
  primary?: boolean;
  onClick: () => void;
}) {
  return (
    <button
      type="button"
      onClick={onClick}
      className={cn(
        // 每项做独立的亮面卡片加一点投影，和浅色外层面板拉开层级，三个选择一眼能分开
        "group flex w-full items-center gap-[0.929rem] rounded-[0.857rem] border border-line bg-panel px-[1rem] py-[1rem] text-left shadow-[0_1px_2px_rgba(15,23,42,0.06)] transition-[background-color,border-color] duration-150 hover:border-accent/45 hover:bg-surface focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent/45",
      )}
    >
      <span
        className={cn(
          "flex h-[2.857rem] w-[2.857rem] shrink-0 items-center justify-center rounded-[0.714rem] [&>svg]:h-[1.429rem] [&>svg]:w-[1.429rem]",
          primary ? "bg-accent-soft text-accent-fg" : "bg-surface-2 text-fg-2",
        )}
      >
        {icon}
      </span>
      <span className="min-w-0 flex-1">
        <span className="block text-[1.071rem] font-semibold leading-[1.4] text-fg">{title}</span>
        <span className="mt-[0.214rem] block text-[0.964rem] leading-[1.55] text-fg-2">{desc}</span>
      </span>
      <ChevronRight className="h-[1.214rem] w-[1.214rem] shrink-0 text-fg-3 transition-transform duration-150 group-hover:translate-x-0.5" />
    </button>
  );
}

function WelcomeFrame({ onClose, children }: { onClose: () => void; children: ReactNode }) {
  const cardRef = useRef<HTMLDivElement>(null);
  const closeRef = useRef(onClose);
  closeRef.current = onClose;

  useEffect(() => {
    const previous = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    const root = cardRef.current;
    root?.focus();
    const onKey = (e: KeyboardEvent) => {
      if (e.isComposing) return;
      if (e.key === "Escape") {
        e.preventDefault();
        closeRef.current();
        return;
      }
      if (e.key !== "Tab") return;
      if (!root) return;
      const focusable = Array.from(
        root.querySelectorAll<HTMLElement>(
          'button:not([disabled]), input:not([disabled]), a[href], [tabindex]:not([tabindex="-1"])',
        ),
      ).filter((el) => el.getClientRects().length > 0);
      if (focusable.length === 0) {
        e.preventDefault();
        root.focus();
        return;
      }
      const first = focusable[0];
      const last = focusable[focusable.length - 1];
      if (e.shiftKey && (document.activeElement === first || document.activeElement === root)) {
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
      className="animate-rise fixed inset-0 z-50 flex items-center justify-center bg-black/45 p-4 max-[620px]:p-2"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <div
        ref={cardRef}
        role="dialog"
        aria-modal="true"
        aria-label="欢迎使用 MailHub"
        tabIndex={-1}
        className="animate-pop relative max-h-[calc(100vh-2rem)] w-[32.857rem] max-w-[calc(100vw-2rem)] overflow-y-auto rounded-[1.143rem] border border-line bg-surface px-[2.143rem] pb-[1.857rem] pt-[2.143rem] text-fg shadow-[0_24px_64px_rgba(15,23,42,0.22),0_2px_8px_rgba(15,23,42,0.08)] outline-none dark:shadow-[0_24px_64px_rgba(0,0,0,0.5),0_2px_8px_rgba(0,0,0,0.35)]"
      >
        {children}
        <button
          type="button"
          aria-label="关闭"
          onClick={onClose}
          className="absolute right-[1rem] top-[1rem] flex h-[2.143rem] w-[2.143rem] items-center justify-center rounded-[0.5rem] text-fg-3 transition-colors hover:bg-surface-2 hover:text-fg focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent/45"
        >
          <X className="h-[1.143rem] w-[1.143rem]" />
        </button>
      </div>
    </div>,
    document.body,
  );
}
