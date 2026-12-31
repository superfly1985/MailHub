import { useEffect, useLayoutEffect, useRef, useState } from "react";

import { MessageList } from "./components/MessageList";
import { ReadingPane } from "./components/ReadingPane";
import { SettingsModal } from "./components/Settings";
import { Sidebar } from "./components/Sidebar";
import { Toasts } from "./components/ui";
import { Welcome } from "./components/Welcome";
import { cn } from "./lib/cn";
import { useAppEvents } from "./lib/events";
import { loadPref, savePref } from "./lib/prefs";
import { useAccounts, useSettings } from "./lib/queries";
import { useTheme } from "./lib/theme";
import { useUi } from "./lib/store";
import { useUpdate } from "./lib/updater";
import { Contacts } from "./pages/Contacts";
import { Stats } from "./pages/Stats";

const DEFAULT_SPLIT = 0.4;
// 小窗口仍保留三栏：列表给足 300px，阅读区至少留 360px，中间分隔条约 6px
const MIN_LIST_WIDTH = 300;
const MIN_READER_WIDTH = 360;
const SPLIT_HANDLE_WIDTH = 6;

export default function App() {
  useAppEvents();
  useTheme();
  const page = useUi((s) => s.page);
  const selectedId = useUi((s) => s.selectedId);
  const accounts = useAccounts();
  const greeted = useRef(false);

  // 启动后静默检查一次更新：只查不下载，失败不打扰（红点靠它点亮）
  useEffect(() => {
    const t = setTimeout(() => {
      void useUpdate.getState().runCheck({ silent: true });
    }, 4000);
    return () => clearTimeout(t);
  }, []);

  // 第一次打开、一个账号都没有：先给云端账号的注册/登录引导（添加邮箱和跳过都在引导里）
  const [welcomeOpen, setWelcomeOpen] = useState(false);
  useEffect(() => {
    if (greeted.current || !accounts.isSuccess) return;
    if (accounts.data.length === 0) {
      greeted.current = true;
      setWelcomeOpen(true);
    }
  }, [accounts.isSuccess, accounts.data]);

  // 设置里关掉阅读窗格后：没选邮件时列表占满，选了之后邮件占满
  const { data: settingsData } = useSettings();
  const paneOff = settingsData?.reading_pane === "off";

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
      <Welcome open={welcomeOpen} onClose={() => setWelcomeOpen(false)} />
      <Toasts />
    </div>
  );
}

/** 邮件页的三栏：列表、拖拽条、阅读窗格。两栏宽度记住上次的比例 */
function MailMain({ paneOff, selectedId }: { paneOff: boolean; selectedId: number | null }) {
  const mainRef = useRef<HTMLElement>(null);
  const [split, setSplit] = useState(() => loadPref("split-ratio", DEFAULT_SPLIT));
  const [mainW, setMainW] = useState(0);
  const splitRef = useRef(split);
  splitRef.current = split;

  useLayoutEffect(() => {
    const el = mainRef.current;
    if (!el) return;
    const apply = () => setMainW(el.clientWidth);
    apply();
    const ro = new ResizeObserver(apply);
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  const maxListWidth = mainW ? Math.max(MIN_LIST_WIDTH, mainW - SPLIT_HANDLE_WIDTH - MIN_READER_WIDTH) : 0;
  const listWidth = mainW ? Math.min(maxListWidth, Math.max(MIN_LIST_WIDTH, mainW * split)) : null;

  const move = (clientX: number) => {
    const rect = mainRef.current?.getBoundingClientRect();
    if (!rect) return;
    // 按像素限制列表宽度：小窗口默认布局自动落在 300px 列表 / 剩余阅读区
    const maxList = Math.max(MIN_LIST_WIDTH, rect.width - SPLIT_HANDLE_WIDTH - MIN_READER_WIDTH);
    const px = Math.min(maxList, Math.max(MIN_LIST_WIDTH, clientX - rect.left));
    setSplit(Math.round((px / rect.width) * 1000) / 1000);
  };

  return (
    <main ref={mainRef} className="flex min-w-0 flex-1">
      {(!paneOff || selectedId === null) && (
        <div
          className={cn("flex min-w-0 flex-col", !paneOff && "shrink-0 grow-0")}
          style={paneOff ? undefined : listWidth !== null ? { width: `${listWidth}px` } : { width: `${split * 100}%` }}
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
