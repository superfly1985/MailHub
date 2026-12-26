// 回复 / 全部回复 / 转发的写信内容拼装。阅读窗格和右键菜单共用，
// 保证两条路径带出来的引用、头信息完全一致。

import { api } from "./api";
import { bodyHtml, forwardHeader, quoteHtml } from "../components/MailFrame";
import type { Addr, MessageDetail } from "./types";

function reSubject(subject: string) {
  return /^\s*(re|回复):/i.test(subject) ? subject : `Re: ${subject}`;
}

function dedupe(list: Addr[]): Addr[] {
  const seen = new Set<string>();
  return list.filter((a) => {
    const k = a.email.toLowerCase();
    if (!k || seen.has(k)) return false;
    seen.add(k);
    return true;
  });
}

export function replyPrefill(d: MessageDetail) {
  return {
    accountId: d.account_id,
    to: d.reply_to.length ? d.reply_to : [{ name: d.from_name, email: d.from_email }],
    subject: reSubject(d.subject),
    html: quoteHtml(d),
    inReplyTo: d.message_id,
    references: [...d.references, ...(d.message_id ? [d.message_id] : [])],
  };
}

export function replyAllPrefill(d: MessageDetail) {
  const sender = d.reply_to.length ? d.reply_to : [{ name: d.from_name, email: d.from_email }];
  const self = d.account_email?.toLowerCase();
  const others = [...d.to, ...d.cc].filter((a) => a.email.toLowerCase() !== self);
  return { ...replyPrefill(d), to: dedupe([...sender, ...others]) };
}

/** 转发：附件也要带上，先落盘再挂进草稿 */
export async function forwardPrefill(d: MessageDetail) {
  const files: { path: string; name: string; size: number }[] = [];
  for (const a of d.attachments.filter((x) => !x.inline)) {
    try {
      const { path } = await api.saveAttachment(a.id);
      files.push({ path, name: a.filename, size: a.size });
    } catch (e) {
      console.error(e);
    }
  }
  return {
    accountId: d.account_id,
    subject: d.subject.match(/^\s*(fw|fwd):/i) ? d.subject : `Fw: ${d.subject}`,
    html: `<p></p><p>---------- 转发邮件 ---------</p>${forwardHeader(d)}${bodyHtml(d)}`,
    attachments: files,
  };
}
