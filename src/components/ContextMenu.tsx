// 通用右键菜单：点外部、Esc、滚动、切窗口都会关掉；支持二级菜单（比如"移动到"列文件夹）。

import { useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";

import { cn } from "../lib/cn";

export interface MenuItem {
  icon?: ReactNode;
  label: string;
  onClick?: () => void;
  danger?: boolean;
  /** 占位分隔线，label 留空 */
  separator?: boolean;
  /** 二级菜单；有它时 onClick 不生效 */
  sub?: MenuItem[];
}

export function ContextMenu({ x, y, items, onClose }: { x: number; y: number; items: MenuItem[]; onClose: () => void }) {
  const ref = useRef<HTMLDivElement>(null);
  const [pos, setPos] = useState({ left: x, top: y });
  const [openSub, setOpenSub] = useState<number | null>(null);

  // 快出屏就往回挪，别让菜单被窗口边缘截掉
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    const r = el.getBoundingClientRect();
    setPos({
      left: Math.min(x, window.innerWidth - r.width - 8),
      top: Math.min(y, window.innerHeight - r.height - 8),
    });
  }, [x, y, items]);

  useEffect(() => {
    const onDown = (e: MouseEvent) => {
      if (!ref.current?.contains(e.target as Node)) onClose();
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    const onScroll = () => onClose();
    document.addEventListener("mousedown", onDown);
    document.addEventListener("keydown", onKey);
    window.addEventListener("scroll", onScroll, true);
    window.addEventListener("resize", onScroll);
    return () => {
      document.removeEventListener("mousedown", onDown);
      document.removeEventListener("keydown", onKey);
      window.removeEventListener("scroll", onScroll, true);
      window.removeEventListener("resize", onScroll);
    };
  }, [onClose]);

  const item = (m: MenuItem, i: number, inSub = false) => {
    if (m.separator) return <div key={i} role="separator" className="my-1 h-px bg-line" />;
    const hasSub = !!m.sub?.length;
    return (
      <div key={i} className="relative" onMouseEnter={() => !inSub && setOpenSub(hasSub ? i : null)}>
        <button
          type="button"
          role="menuitem"
          aria-haspopup={hasSub ? "menu" : undefined}
          onClick={() => {
            if (hasSub) return;
            onClose();
            m.onClick?.();
          }}
          className={cn(
            "flex h-8 w-full items-center gap-2 rounded-md px-2.5 text-left text-[0.929rem] transition-colors",
            m.danger ? "text-danger hover:bg-danger/10" : "text-fg-2 hover:bg-surface-2 hover:text-fg",
          )}
        >
          {m.icon && <span className="flex h-4 w-4 shrink-0 items-center justify-center [&>svg]:h-4 [&>svg]:w-4">{m.icon}</span>}
          <span className="min-w-0 flex-1 truncate">{m.label}</span>
          {hasSub && <span className="text-fg-3">›</span>}
        </button>
        {hasSub && openSub === i && (
          <div className="animate-rise absolute left-full top-0 z-10 ml-1 max-h-72 w-44 overflow-y-auto rounded-lg border border-line bg-surface p-1 shadow-lg">
            {m.sub!.map((s, j) => item(s, j, true))}
          </div>
        )}
      </div>
    );
  };

  return createPortal(
    <div
      ref={ref}
      role="menu"
      style={{ left: pos.left, top: pos.top }}
      className="animate-pop fixed z-[70] min-w-44 rounded-lg border border-line bg-surface p-1 shadow-xl"
      onContextMenu={(e) => e.preventDefault()}
    >
      {items.map((m, i) => item(m, i))}
    </div>,
    document.body,
  );
}
