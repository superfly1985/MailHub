// 独立窗口的根：写信窗口、阅读窗口。main.tsx 按窗口标签决定渲染 App 还是这里。

import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { CircleX, Mail } from "lucide-react";
import { useEffect, useRef, useState } from "react";

import { ComposeWindow } from "./components/Compose";
import { FullMessage } from "./components/ReadingPane";
import { EmptyState, Spinner, Toasts } from "./components/ui";
import { useMailActions, useMessage, useSettings } from "./lib/queries";
import { useTheme } from "./lib/theme";
import type { ComposePrefill } from "./lib/store";
import { takeComposePrefill } from "./lib/windows";

export function PopoutRoot({ role }: { role: { kind: "compose"; seq: string } | { kind: "reader"; id: number } }) {
  // 独立窗口也要应用主题和字号，不然深色模式下写信窗是白的
  useTheme();
  return (
    <>
      {role.kind === "compose" ? <ComposePopout /> : <ReaderPopout id={role.id} />}
      <Toasts />
    </>
  );
}

/** 写信窗口：开窗时 Rust 把这次要写的内容存好了，按自己的标签来取 */
function ComposePopout() {
  const [prefill, setPrefill] = useState<ComposePrefill | null | undefined>(undefined);
  const asked = useRef(false);

  useEffect(() => {
    // StrictMode 下 effect 会跑两遍，取一次就够（取的内容不销毁，两遍拿到的是同一份）
    if (asked.current) return;
    asked.current = true;
    void takeComposePrefill()
      .then(setPrefill)
      .catch(() => setPrefill(null));
  }, []);

  if (prefill === undefined) {
    return (
      <div className="flex h-full items-center justify-center text-fg-3">
        <Spinner className="h-5 w-5" />
      </div>
    );
  }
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
    <div className="@container flex h-full flex-col bg-surface">
      <FullMessage d={d} active />
    </div>
  );
}
