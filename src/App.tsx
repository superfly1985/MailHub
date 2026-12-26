import { useEffect, useRef } from "react";

import { Compose } from "./components/Compose";
import { MessageList } from "./components/MessageList";
import { ReadingPane } from "./components/ReadingPane";
import { SettingsModal } from "./components/Settings";
import { Sidebar } from "./components/Sidebar";
import { Toasts } from "./components/ui";
import { useAppEvents } from "./lib/events";
import { useAccounts, useSettings } from "./lib/queries";
import { useUi } from "./lib/store";
import { Contacts } from "./pages/Contacts";
import { Stats } from "./pages/Stats";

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
      document.documentElement.classList.toggle("dark", theme === "dark" || (theme === "system" && mq.matches));
      document.documentElement.dataset.font = font;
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
      {page === "mail" && (!paneOff || selectedId === null) && <MessageList />}
      {page === "mail" && <ReadingPane back={paneOff} />}
      {page === "contacts" && <Contacts />}
      {page === "stats" && <Stats />}
      <Compose />
      <SettingsModal />
      <Toasts />
    </div>
  );
}
