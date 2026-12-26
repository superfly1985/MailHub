// 主题和字号的应用逻辑。主窗口和写信/阅读独立窗口共用——
// 独立窗口不复用的话，深色模式下写信窗永远是白的。
import { invoke } from "@tauri-apps/api/core";
import { useEffect } from "react";

import { useSettings } from "./queries";

export function useTheme() {
  const { data: settings } = useSettings();
  const theme = settings?.theme ?? "system";
  const font = settings?.font_scale ?? "normal";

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
}
