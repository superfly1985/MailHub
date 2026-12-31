// 附件界面内预览对话框：只显示常见位图和纯文本；其他类型或预览失败时提供默认程序打开。

import { useQueryClient } from "@tanstack/react-query";
import { save } from "@tauri-apps/plugin-dialog";
import { useEffect, useState } from "react";

import { SettingsDialog } from "./settings-ui";
import { Button, Spinner } from "./ui";
import { api, system } from "../lib/api";
import { errorText, toastError, useUi } from "../lib/store";
import type { Attachment, AttachmentPreview } from "../lib/types";

type LoadState =
  | { status: "loading"; step: "full" | "preview" }
  | { status: "ready"; preview: AttachmentPreview }
  | { status: "error"; message: string };

export function AttachmentPreviewModal({
  messageId,
  emlAvailable,
  attachment,
  onClose,
}: {
  messageId: number;
  emlAvailable: boolean;
  attachment: Attachment;
  onClose: () => void;
}) {
  const qc = useQueryClient();
  const [state, setState] = useState<LoadState>({ status: "loading", step: emlAvailable ? "preview" : "full" });
  const [targetId, setTargetId] = useState<number>(attachment.id);

  useEffect(() => {
    let cancelled = false;
    void (async () => {
      try {
        let id = attachment.id;
        if (!emlAvailable) {
          await api.fetchFull(messageId);
          const fresh = await api.message(messageId);
          if (cancelled) return;
          qc.setQueryData(["message", messageId], fresh);
          void qc.invalidateQueries({ queryKey: ["messages"] });
          // 下载完整邮件后附件行会重建，ID 会变，按 idx（退而同名）找回新的附件
          const match =
            fresh.attachments.find((a) => a.idx === attachment.idx) ??
            fresh.attachments.find((a) => a.filename === attachment.filename);
          if (!match) throw new Error("下载完整邮件后没有找到这个附件");
          id = match.id;
          setTargetId(id);
          if (cancelled) return;
          setState({ status: "loading", step: "preview" });
        }
        const preview = await system.previewAttachment(id);
        if (!cancelled) setState({ status: "ready", preview });
      } catch (e) {
        if (!cancelled) setState({ status: "error", message: errorText(e) });
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [messageId, emlAvailable, attachment.id, attachment.idx, attachment.filename, qc]);

  const openDefault = async () => {
    try {
      await system.openAttachment(targetId);
      onClose();
    } catch (e) {
      toastError(e);
    }
  };

  const saveOne = async () => {
    try {
      const path = await save({ defaultPath: attachment.filename, title: "保存附件" });
      if (!path) return;
      const { path: saved } = await api.saveAttachment(targetId, path);
      useUi.getState().pushToast({ kind: "success", text: `已保存 ${attachment.filename}`, detail: saved });
    } catch (e) {
      toastError(e);
    }
  };

  return (
    <SettingsDialog
      title={attachment.filename}
      onClose={onClose}
      widthClass="max-w-5xl"
      footer={
        <>
          <Button size="lg" variant="ghost" onClick={onClose}>
            关闭
          </Button>
          <Button size="lg" variant="secondary" onClick={() => void saveOne()}>
            保存到…
          </Button>
          <Button size="lg" variant="primary" onClick={() => void openDefault()}>
            用默认程序打开
          </Button>
        </>
      }
    >
      <div>
        {state.status === "loading" ? (
          <div className="flex min-h-64 flex-col items-center justify-center gap-2 text-[0.929rem] text-fg-3">
            <Spinner className="h-5 w-5" />
            <span>{state.step === "full" ? "正在下载完整邮件…" : "正在载入附件预览…"}</span>
          </div>
        ) : state.status === "error" ? (
          <div className="flex min-h-64 flex-col items-center justify-center gap-2 px-6 text-center">
            <div className="text-[1.071rem] font-medium">无法在界面内预览</div>
            <div className="max-w-md text-[0.929rem] leading-relaxed text-fg-2">{state.message}</div>
            <Button size="lg" className="mt-2" onClick={() => void openDefault()}>
              用默认程序打开
            </Button>
          </div>
        ) : state.preview.kind === "image" ? (
          <div className="flex min-h-64 items-center justify-center rounded-lg bg-surface-2/50 p-4">
            <img
              src={`data:${state.preview.mime};base64,${state.preview.bytes_base64 ?? ""}`}
              alt={state.preview.filename || attachment.filename}
              className="max-h-[65vh] max-w-full rounded object-contain"
            />
          </div>
        ) : (
          <pre className="max-h-[65vh] overflow-auto whitespace-pre-wrap break-words rounded-lg border border-line bg-surface-2/40 p-3 font-mono text-[0.929rem] leading-relaxed select-text">
            {state.preview.text ?? ""}
          </pre>
        )}
      </div>
    </SettingsDialog>
  );
}
