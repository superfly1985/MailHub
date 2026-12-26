// 独立窗口：写信、读邮件。每个窗口都是同一份前端代码，用 URL 查询参数区分角色。
// 写信窗口点 X 只是收起（Rust 壳拦住关窗事件改成隐藏），草稿自动保存，内容不会丢。

import { invoke } from "@tauri-apps/api/core";
import { emit } from "@tauri-apps/api/event";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";

import type { ComposePrefill } from "./store";

/** 主窗口刷新事件：写信窗口存了草稿或发了信，让其它窗口的列表跟着刷新 */
export const REFRESH_EVENT = "mailhub-refresh";

/** 当前窗口的角色：主窗口返回 null */
export function windowRole(): { kind: "compose" | "reader"; arg: string } | null {
  const params = new URLSearchParams(location.search);
  const w = params.get("w");
  if (w !== "compose" && w !== "reader") return null;
  return { kind: w, arg: params.get("arg") ?? "" };
}

let composeSeq = Date.now();

/** 开一个写信窗口（回复、转发、写草稿都走这里）；带的内容放进 localStorage，新窗口自己取 */
export function openComposeWindow(prefill?: ComposePrefill) {
  const seq = ++composeSeq;
  try {
    localStorage.setItem(`mailhub:compose-prefill-${seq}`, JSON.stringify(prefill ?? {}));
  } catch {
    // 内容太大存不下时窗口会拿到空白信，正常使用碰不到
  }
  void invoke("open_window", { kind: "compose", arg: String(seq) }).catch(console.error);
}

/** 在独立窗口里读这封邮件；已开着就直接置前 */
export function openReaderWindow(id: number) {
  void invoke("open_window", { kind: "reader", arg: String(id) }).catch(console.error);
}

/** 写信窗口的收场：发送成功、存了草稿之后收起来（隐藏而不是销毁，内容还在） */
export async function finishCompose() {
  try {
    await emit(REFRESH_EVENT, {});
  } catch {
    // 通知不到主窗口也没关系，那边有自动刷新兜底
  }
  try {
    await getCurrentWebviewWindow().hide();
  } catch {
    // 不在独立窗口里就忽略
  }
}

/** 独立窗口里动了邮件（标已读、删除）后，让主窗口的列表也跟上 */
export async function notifyIfPopout() {
  if (windowRole() === null) return;
  try {
    await emit(REFRESH_EVENT, {});
  } catch {
    // 同上
  }
}
