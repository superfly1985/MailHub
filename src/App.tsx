import { invoke } from "@tauri-apps/api/core";
import { useEffect, useRef, useState } from "react";

import { MessageList } from "./components/MessageList";
import { ReadingPane } from "./components/ReadingPane";
import { SettingsModal } from "./components/Settings";
import { Sidebar } from "./components/Sidebar";
import { Toasts } from "./components/ui";
import { cn } from "./lib/cn";
import { useAppEvents } from "./lib/events";
import { loadPref, savePref } from "./lib/prefs";
import { useAccounts, useSettings } from "./lib/queries";
import { useUi } from "./lib/store";
import { Contacts } from "./pages/Contacts";
import { Stats } from "./pages/Stats";

const DEFAULT_SPLIT = 0.4;
const MIN_SPLIT = 0.2;
const MAX_SPLIT = 0.78;

export default function App() {
  useAppEvents();
  const page = useUi((s) => s.page);
  const selectedId = useUi((s) => s.selectedId);
  const settings = useSettings();
  const accounts = useAccounts();
  const greeted = useRef(false);

  // 主题和字号跟着设置走
  const theme = settings.data?.theme ?? "system";
  const font = settings.data?.font_scale ?? "normal";
  useEffect(() => {
    const mq = window.matchMedia("(prefers-color-scheme: dark)");
    const apply = () => {
      const dark = theme === "dark" || (theme === "system" && mq.matches);
      document.documentElement.classList.toggle("dark", dark);
      document.documentElement.dataset.font = font;
      // 标题栏等原生部件跟不了 CSS 类，要走窗口主题
      void invoke("set_window_theme", { theme: dark ? "dark" : "light" }).catch(() => {});
    };
    apply();
    mq.addEventListener("change", apply);
    return () => mq.removeEventListener("change", apply);
  }, [theme, font]);

  // 第一次打开、一个账号都没有：直接带到添加页
  useEffect(() => {
    if (greeted.current || !accounts.isSuccess) return;
    if (accounts.data.length === 0) {
      greeted.current = true;
      useUi.getState().openSettings("accounts");
    }
  }, [accounts.isSuccess, accounts.data]);

  // 设置里关掉阅读窗格后：没选邮件时列表占满，选了之后邮件占满
  const paneOff = settings.data?.reading_pane === "off";

  return (
    <div className="flex h-full overflow-hidden">
      <Sidebar />
      {page === "mail" ? (
        <MailMain paneOff={paneOff} selectedId={selectedId} />
      ) : page === "contacts" ? (
        <Contacts />
      ) : (
        <Stats />
      )}
      <SettingsModal />
      <Toasts />
    </div>
  );
}

/** 邮件页的三栏：列表、拖拽条、阅读窗格。两栏宽度记住上次的比例 */
function MailMain({ paneOff, selectedId }: { paneOff: boolean; selectedId: number | null }) {
  const mainRef = useRef<HTMLElement>(null);
  const [split, setSplit] = useState(() => loadPref("split-ratio", DEFAULT_SPLIT));
  const splitRef = useRef(split);
  splitRef.current = split;

  const move = (clientX: number) => {
    const rect = mainRef.current?.getBoundingClientRect();
    if (!rect) return;
    const ratio = Math.min(MAX_SPLIT, Math.max(MIN_SPLIT, (clientX - rect.left) / rect.width));
    setSplit(Math.round(ratio * 1000) / 1000);
  };

  return (
    <main ref={mainRef} className="flex min-w-0 flex-1">
      {(!paneOff || selectedId === null) && (
        <div
          className={cn("flex min-w-0 flex-col", !paneOff && "shrink-0 grow-0")}
          style={paneOff ? undefined : { width: `${split * 100}%` }}
        >
          <MessageList />
        </div>
      )}
      {!paneOff && (
        <div
          role="separator"
          aria-orientation="vertical"
          title="拖动调整两栏宽度，双击恢复"
          onPointerDown={(e) => e.currentTarget.setPointerCapture(e.pointerId)}
          onPointerMove={(e) => {
            if (e.buttons & 1) move(e.clientX);
          }}
          onPointerUp={(e) => {
            e.currentTarget.releasePointerCapture(e.pointerId);
            savePref("split-ratio", splitRef.current);
          }}
          onDoubleClick={() => {
            setSplit(DEFAULT_SPLIT);
            savePref("split-ratio", DEFAULT_SPLIT);
          }}
          className="w-1.5 shrink-0 cursor-col-resize bg-transparent transition-colors hover:bg-accent/30"
        />
      )}
      <div className="flex min-w-0 flex-1 flex-col">
        <ReadingPane back={paneOff} />
      </div>
    </main>
  );
}
