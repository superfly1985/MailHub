// 后端推过来的事件：有变化就刷新列表，新邮件弹个提示。

import { useQueryClient } from "@tanstack/react-query";
import { listen } from "@tauri-apps/api/event";
import { useEffect } from "react";

import { refreshLists, refreshStats } from "./queries";
import { useUi } from "./store";
import type { AppEvent } from "./types";
import { REFRESH_EVENT } from "./windows";

export function useAppEvents() {
  const queryClient = useQueryClient();
  const pushToast = useUi((s) => s.pushToast);

  useEffect(() => {
    // 写信窗口存草稿/发信后广播一下，这里把本地列表刷出来
    const unlistenRefresh = listen<{ toast?: { kind: "success" | "info"; text: string; detail?: string } }>(REFRESH_EVENT, ({ payload }) => {
      void refreshLists(queryClient);
      // 发信成功的提示由主窗口显示：写信窗口随即收起，弹在那边看不见
      if (payload?.toast) pushToast(payload.toast);
    });
    let timer: number | undefined;
    let disposed = false;
    let listsDirty = false;
    let accountsDirty = false;
    const unlisten = listen<AppEvent>("mailhub-event", ({ payload }) => {
      if (payload.type === "new_messages" && payload.messages.length > 0) {
        const m = payload.messages[0];
        const more = payload.messages.length > 1 ? ` 等 ${payload.messages.length} 封` : "";
        pushToast({
          kind: "info",
          text: `${m.from_name || m.from_email}${more}`,
          detail: m.subject || "(无主题)",
        });
      }
      // 事件常常连着来（同步一个文件夹一发），攒 200ms 再刷新。
      // 这段时间里出现过哪几类变化要分别记下来：同步的最后一条总是账号状态，只看它会漏掉前面的"邮件变了"
      if (payload.type === "account_status") accountsDirty = true;
      else listsDirty = true;
      window.clearTimeout(timer);
      timer = window.setTimeout(() => {
        if (disposed) return;
        // 列表变了就连账号一起刷；只有账号状态变了才单独刷账号
        if (listsDirty) {
          listsDirty = false;
          void refreshLists(queryClient);
          void refreshStats(queryClient);
        } else if (accountsDirty) {
          void queryClient.invalidateQueries({ queryKey: ["accounts"] });
        }
        accountsDirty = false;
      }, 200);
    });
    return () => {
      disposed = true;
      window.clearTimeout(timer);
      void unlisten.then((f) => f());
      void unlistenRefresh.then((f) => f());
    };
  }, [queryClient, pushToast]);
}
