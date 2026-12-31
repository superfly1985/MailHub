//! 发信、草稿、附件。

use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::address::Addr;
use crate::db::{self, NewAttachment, NewMessage};
use crate::error::{Error, Result};
use crate::mail::{build, mime, smtp};
use crate::model::*;
use crate::text;

use super::{blocking, safe_filename, Service};

/// 单封邮件附件总大小上限（主流服务商限制 50MB）
const MAX_MESSAGE_SIZE: usize = 50 * 1024 * 1024;

/// 调用方给的目标当目录看：本来就是目录，或者以分隔符结尾（目录可能还不存在，比如 `D:\下载\`）
fn is_directory(t: &Path) -> bool {
    t.is_dir() || t.file_name().is_none() || t.to_string_lossy().ends_with(['/', '\\'])
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MessagePage {
    pub messages: Vec<MessageSummary>,
    pub total: i64,
}

/// 去掉空地址、格式不对的地址和重复的
fn clean_addresses(list: &[Addr]) -> Vec<Addr> {
    let mut out = Vec::new();
    for a in list {
        let email = a.email.trim().to_string();
        if !email.contains('@') {
            continue;
        }
        if out.iter().any(|x: &Addr| x.email.eq_ignore_ascii_case(&email)) {
            continue;
        }
        out.push(Addr::new(a.name.trim(), email));
    }
    out
}

impl Service {
    // ---------- 附件 ----------

    /// 把附件从邮件原文里提取出来落盘，返回文件路径。
    /// 不给 `target` 就放到 MailHub 的附件目录；给了目录就放进去；给了文件路径就按它存。
    pub fn save_attachment(&self, attachment_id: i64, target: Option<&Path>) -> Result<String> {
        let att = self.ctx().store.get_attachment(attachment_id)?;
        let (data, filename, _) = self.attachment_data(attachment_id)?;
        let out = match target {
            Some(t) if is_directory(t) => t.join(&filename),
            Some(t) => t.to_path_buf(),
            None => {
                let dir = self.ctx().paths.attachment_dir(att.message_id);
                std::fs::create_dir_all(&dir)?;
                dir.join(&filename)
            }
        };
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&out, data)?;
        Ok(crate::config::display_path(&out))
    }

    /// 附件内容 + 文件名 + 类型（下载、本地 HTTP 用）
    pub fn attachment_data(&self, attachment_id: i64) -> Result<(Vec<u8>, String, String)> {
        let att = self.ctx().store.get_attachment(attachment_id)?;
        let eml = self
            .ctx()
            .store
            .eml_path_of(att.message_id)?
            .ok_or_else(|| Error::general("这封邮件的原文还没下载到本地，请先打开它再试"))?;
        let raw = std::fs::read(&eml).map_err(|e| Error::general(format!("读取邮件原文失败: {e}")))?;
        let parsed = mime::parse_full(&raw)?;
        let idx = att.idx.max(0) as usize;
        let data = parsed
            .attachments
            .get(idx)
            .filter(|a| a.filename == att.filename)
            .or_else(|| parsed.attachments.iter().find(|a| a.filename == att.filename))
            .ok_or(Error::AttachmentNotFound(attachment_id))?;
        Ok((data.data.clone(), safe_filename(&data.filename), data.content_type.clone()))
    }

    /// 邮件里的 cid 内嵌图片（界面显示邮件时取图用）
    pub fn cid_image(&self, message_id: i64, token: &str) -> Result<(Vec<u8>, String)> {
        let eml = self
            .ctx()
            .store
            .eml_path_of(message_id)?
            .ok_or_else(|| Error::general("邮件原文未下载"))?;
        let raw = std::fs::read(&eml)?;
        let parsed = mime::parse_full(&raw)?;
        for a in &parsed.attachments {
            if a.content_id.as_deref().is_some_and(|cid| text::cid_token(cid) == token) {
                return Ok((a.data.clone(), a.content_type.clone()));
            }
        }
        Err(Error::general("没有找到这张图片"))
    }

    // ---------- 发送 ----------

    /// 发送邮件：组装 MIME → SMTP 投递 → 本地"已发送"留一份（下次同步时和服务器对账）。
    pub async fn send(&self, mut req: SendRequest) -> Result<SendResult> {
        let account = self.account_or_default(req.account_id.as_deref())?;
        let secret = self
            .load_secret(&account.id)?
            .ok_or_else(|| Error::auth("这个账号还没有保存授权码"))?;
        let to = clean_addresses(&req.to);
        let cc = clean_addresses(&req.cc);
        let bcc = clean_addresses(&req.bcc);
        if to.is_empty() && cc.is_empty() && bcc.is_empty() {
            return Err(Error::config("请填写收件人"));
        }
        let html_body = req.html.clone().unwrap_or_default();
        let mut text_body = match &req.text {
            Some(t) if !t.trim().is_empty() => t.clone(),
            _ if !html_body.trim().is_empty() => text::html_to_text(&html_body),
            _ => String::new(),
        };
        if text_body.trim().is_empty() && req.attachments.is_empty() {
            return Err(Error::config("请填写邮件内容或添加附件"));
        }
        let mut attachments = Vec::new();
        for a in &req.attachments {
            let file = build::attachment_from_file(Path::new(&a.path))?;
            if attachments.iter().map(|f: &build::OutgoingAttachment| f.data.len()).sum::<usize>() + file.data.len()
                > MAX_MESSAGE_SIZE
            {
                return Err(Error::config("附件总大小超过 50MB，请压缩或删掉一些"));
            }
            attachments.push(file);
        }
        // 只有附件没有正文时补默认标题和正文，避免发出空标题空正文的邮件
        if text_body.trim().is_empty() && !attachments.is_empty() {
            let names = attachments
                .iter()
                .map(|a| a.filename.as_str())
                .collect::<Vec<_>>()
                .join("、");
            if req.subject.trim().is_empty() {
                req.subject = format!("附件邮件：{names}");
            }
            text_body = format!("此邮件仅有附件{names}");
        }

        let from = Addr::new(account.display_name.clone(), account.email.clone());
        let message_id = build::new_message_id(from.domain().unwrap_or(""));
        let outgoing = build::Outgoing {
            from: &from,
            to: &to,
            cc: &cc,
            bcc: &bcc,
            reply_to: &[],
            subject: req.subject.trim(),
            html: &html_body,
            text: &text_body,
            attachments: &attachments,
            message_id: &message_id,
            in_reply_to: req.in_reply_to.as_deref(),
            references: &req.references,
        };
        let raw = build::build(&outgoing)?;
        // 信封收件人 = 收件 + 抄送 + 密送（密送只出现在信封里）
        let mut envelope: Vec<String> = to.iter().map(|a| a.email.clone()).collect();
        envelope.extend(cc.iter().map(|a| a.email.clone()));
        envelope.extend(bcc.iter().map(|a| a.email.clone()));

        let acc = account.clone();
        let smtp_password = secret.smtp_password().to_string();
        let raw_for_smtp = raw.clone();
        let smtp_response =
            blocking(move || smtp::send_mail(&acc, &smtp_password, &raw_for_smtp, &envelope)).await?;

        let sent_at = db::now();
        let saved_to_sent = self.record_sent(
            &account,
            &raw,
            &from,
            &to,
            &cc,
            &bcc,
            &req,
            &message_id,
            &text_body,
            &html_body,
            &attachments,
            sent_at,
        );
        // 回复/转发成功后把原邮件标一下
        if let Some(mid) = req.in_reply_to.as_deref().filter(|s| !s.is_empty()) {
            let lower = req.subject.trim_start().to_ascii_lowercase();
            let _ = self
                .ctx()
                .store
                .mark_answered_by_msg_id(mid, lower.starts_with("fw:") || lower.starts_with("fwd:"));
        }
        if let Some(d) = req.draft_id {
            let _ = self.ctx().store.delete_draft(d);
        }
        Ok(SendResult {
            message_id,
            sent_at,
            account_email: account.email.clone(),
            smtp_response: Some(smtp_response),
            saved_to_sent,
            warning: None,
        })
    }

    /// 发成功的邮件在本地"已发送"里留一份。服务器那份不用管：
    /// 服务商自动存的，下次同步会按 Message-ID 把这条认领；不自动存的，同步线程会补传。
    #[allow(clippy::too_many_arguments)]
    fn record_sent(
        &self,
        account: &Account,
        raw: &[u8],
        from: &Addr,
        to: &[Addr],
        cc: &[Addr],
        bcc: &[Addr],
        req: &SendRequest,
        message_id: &str,
        text_body: &str,
        html_body: &str,
        attachments: &[build::OutgoingAttachment],
        sent_at: i64,
    ) -> bool {
        let store = &self.ctx().store;
        let Ok(Some(sent)) = store.folder_by_role(&account.id, FolderRole::Sent) else {
            return false;
        };
        let atts: Vec<NewAttachment> = attachments
            .iter()
            .enumerate()
            .map(|(i, a)| NewAttachment {
                idx: i as i32,
                filename: a.filename.clone(),
                content_type: a.content_type.clone(),
                size: a.data.len() as i64,
                content_id: a.cid.clone(),
                inline: false,
            })
            .collect();
        let m = NewMessage {
            account_id: account.id.clone(),
            folder_id: sent.id,
            message_id: Some(message_id.to_string()),
            in_reply_to: req.in_reply_to.clone().filter(|s| !s.is_empty()),
            references: req.references.clone(),
            subject: req.subject.trim().to_string(),
            from: from.clone(),
            to: to.to_vec(),
            cc: cc.to_vec(),
            bcc: bcc.to_vec(),
            date: sent_at,
            internal_date: sent_at,
            size: raw.len() as i64,
            unread: false,
            has_attachments: !atts.is_empty(),
            attachment_count: atts.len() as i32,
            snippet: text::snippet(text_body, 160),
            headers: json!({ "mailhub_sent": true }),
            downloaded: true,
            attachments: atts,
            ..Default::default()
        };
        let Ok((id, _)) = store.upsert_message(&m) else {
            return false;
        };
        let path = self.ctx().paths.eml_path(&account.id, id);
        let ok = (|| -> Result<()> {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            std::fs::write(&path, raw)?;
            store.set_body(
                id,
                text_body,
                html_body,
                true,
                Some(&path.to_string_lossy()),
                &m.attachments,
            )
        })();
        ok.is_ok()
    }

    // ---------- 草稿 ----------

    pub fn list_drafts(&self, account_id: Option<&str>) -> Result<Vec<Draft>> {
        self.ctx().store.list_drafts(account_id)
    }

    /// 草稿只存在本地（保存快、不依赖网络），发送时才走账号的 SMTP
    pub fn save_draft(&self, draft: Draft) -> Result<Draft> {
        let account = self.account_or_default(Some(&draft.account_id))?;
        let d = Draft {
            account_id: account.id,
            ..draft
        };
        let id = self.ctx().store.upsert_draft(&d)?;
        self.ctx().store.get_draft(id)
    }

    pub fn get_draft(&self, id: i64) -> Result<Draft> {
        self.ctx().store.get_draft(id)
    }

    pub fn delete_draft(&self, id: i64) -> Result<()> {
        self.ctx().store.delete_draft(id)
    }
}
