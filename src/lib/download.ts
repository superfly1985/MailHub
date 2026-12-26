// 附件批量下载：优先用记住的目录（不再弹窗），没有记住过才让用户选一次并记住。
// 同名文件自动加序号，不覆盖。

import { open } from "@tauri-apps/plugin-dialog";

import { api, system } from "./api";
import { loadPref, removePref, savePref } from "./prefs";
import { useUi } from "./store";
import type { Attachment } from "./types";

const DIR_KEY = "download-dir";

/** 一键下载全部附件。选过的目录会被记住，下次直接落盘。 */
export async function downloadAllAttachments(atts: Attachment[]) {
  const files = atts.filter((a) => !a.inline);
  if (files.length === 0) return;
  const pushToast = useUi.getState().pushToast;

  let dir = loadPref<string>(DIR_KEY, "");
  if (!dir) {
    const picked = await open({ directory: true, multiple: false, title: "下载附件到" });
    dir = (Array.isArray(picked) ? picked[0] : picked) ?? "";
    if (!dir) return;
    savePref(DIR_KEY, dir);
  }

  const used = new Map<string, number>();
  const target = (name: string) => {
    const n = used.get(name) ?? 0;
    used.set(name, n + 1);
    if (n === 0) return `${dir}/${name}`;
    const dot = name.lastIndexOf(".");
    const stem = dot > 0 ? name.slice(0, dot) : name;
    const ext = dot > 0 ? name.slice(dot) : "";
    return `${dir}/${stem}(${n + 1})${ext}`;
  };

  try {
    let saved = "";
    for (const a of files) {
      const r = await api.saveAttachment(a.id, target(a.filename));
      saved = r.path;
    }
    pushToast({
      kind: "success",
      text: `已下载 ${files.length} 个附件`,
      detail: dir,
      // 点一下直接在资源管理器里看到文件
      action: { label: "打开文件夹", run: () => void system.showInFolder(saved).catch(() => {}) },
    });
  } catch (e) {
    // 目录多半被删了或没权限：忘掉它，下次重新选
    removePref(DIR_KEY);
    useUi.getState().pushToast({
      kind: "error",
      text: "附件下载失败",
      detail: e instanceof Error ? e.message : String(e),
    });
  }
}
