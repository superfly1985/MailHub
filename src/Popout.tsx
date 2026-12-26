// 独立窗口的根：写信窗口、阅读窗口。main.tsx 按 ?w= 参数决定渲染 App 还是这里。

import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { CircleX, Mail } from "lucide-react";
import { useEffect, useState } from "react";

import { ComposeWindow } from "./components/Compose";
import { FullMessage } from "./components/ReadingPane";
import { EmptyState, Spinner } from "./components/ui";
import { useMailActions, useMessage, useSettings } from "./lib/queries";
import { loadPref, removePref } from "./lib/prefs";
import type { ComposePrefill } from "./lib/store";

export function PopoutRoot({ role }: { role: { kind: "compose" | "reader"; arg: string } }) {
  if (role.kind === "compose") return <ComposePopout seq={role.arg} />;
  return <ReaderPopout id={Number(role.arg)} />;
}

/** 写信窗口：启动时从 localStorage 取这次要写的内容 */
function ComposePopout({ seq }: { seq: string }) {
  const [prefill] = useState<ComposePrefill | null>(() => {
    const key = `mailhub:compose-prefill-${seq}`;
    const p = loadPref<ComposePrefill | null>(key, null);
    removePref(key);
    return p;
  });
  if (!prefill) {
    return <EmptyState icon={<Mail />} title="拿不到这次要写的内容" hint="关掉这个窗口，从主界面重新点写信" />;
  }
  return <ComposeWindow prefill={prefill} />;
}

/** 阅读窗口：按 id 拉邮件全文，打开即标已读（跟设置走） */
function ReaderPopout({ id }: { id: number }) {
  const { data: d, isPending, isError, error } = useMessage(id);
  const { setFlags } = useMailActions();
  const settings = useSettings();

  useEffect(() => {
    if (!d) return;
    void getCurrentWebviewWindow().setTitle(d.subject || "邮件阅读").catch(() => {});
    if (d.unread && (settings.data?.mark_read_on_open ?? true)) void setFlags([id], { unread: false });
    // 只在刚拿到这封邮件时做一次
  }, [d?.id]);

  if (isPending) {
    return (
      <div className="flex h-full items-center justify-center text-fg-3">
        <Spinner className="h-5 w-5" />
      </div>
    );
  }
  if (isError || !d) {
    return <EmptyState icon={<CircleX />} title="打不开这封邮件" hint={error instanceof Error ? error.message : String(error)} />;
  }
  return (
    <div className="flex h-full flex-col bg-surface">
      <FullMessage d={d} active />
    </div>
  );
}
