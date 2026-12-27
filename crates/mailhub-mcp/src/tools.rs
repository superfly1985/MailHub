//! MCP 工具。每个工具都只做三件事：整理参数 → 调主程序的本地接口 → 把结果压成 agent 好读的样子。

use std::sync::Arc;

use mailhub_core::address::Addr;
use mailhub_core::model::FolderRole;
use rmcp::{
    ErrorData, ServerHandler,
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    tool, tool_handler, tool_router,
};
use serde_json::{json, Value};

use crate::args::*;
use crate::fmt;
use crate::hub::{Hub, with_query};
use crate::support::{
    addr_of, collect_attachments, folder_menu, invalid, paging, parse_addresses, push_flag, push_num, push_opt, role, text,
};

pub struct MailTools {
    hub: Arc<Hub>,
    tool_router: ToolRouter<Self>,
}

impl MailTools {
    pub fn new(hub: Arc<Hub>) -> Self {
        Self {
            hub,
            tool_router: Self::tool_router(),
        }
    }

    /// 账号 + 各自的文件夹。停用的账号不查文件夹（它没有连接）
    async fn list_accounts(&self) -> Result<String, ErrorData> {
        let list: Vec<Value> = self.hub.get("/accounts").await?.as_array().cloned().unwrap_or_default();
        let mut folders_by_account: Vec<(String, Vec<Value>)> = Vec::new();
        for a in &list {
            let id = a["id"].as_str().unwrap_or_default().to_string();
            if !a["enabled"].as_bool().unwrap_or(false) {
                continue;
            }
            let folders = self.hub.get(&with_query("/folders", &[("account_id", id.clone())])).await;
            let folders = folders.unwrap_or_default().as_array().cloned().unwrap_or_default();
            folders_by_account.push((id, folders));
        }
        Ok(fmt::accounts(&list, &folders_by_account))
    }
}

#[tool_router]
impl MailTools {
    #[tool(
        name = "mail_accounts",
        description = "列出已挂接的邮箱账号：连接状态、未读数、是否已保存授权码（has_credentials）、各自的文件夹。其它工具要用的 account_id、folder_id 都从这里拿。",
        annotations(read_only_hint = true)
    )]
    async fn accounts(&self) -> Result<String, ErrorData> {
        self.list_accounts().await
    }

    #[tool(
        name = "mail_account_add",
        description = "添加或更新邮箱账号：邮箱地址 + 授权码（服务商设置里生成的客户端授权码，不是网页登录密码）。服务商和服务器参数按邮箱自动识别，一般不用填；保存后默认测试收发连接（不会发邮件）。授权码交给 MailHub 存进 Windows 凭据管理器，本工具的返回不含授权码。邮箱已存在时不动它，返回 status=exists；要更新授权码先征得用户同意，再带 update=true 重新调用。",
        annotations(read_only_hint = false, destructive_hint = false, idempotent_hint = false)
    )]
    async fn account_add(&self, Parameters(a): Parameters<AccountAddArgs>) -> Result<String, ErrorData> {
        let email = a.email.trim().to_string();
        if email.is_empty() || !email.contains('@') {
            return Err(invalid("需要有效的邮箱地址 email"));
        }
        if a.auth_code.trim().is_empty() {
            return Err(invalid("需要邮箱授权码 auth_code（在邮箱设置里生成，不是网页登录密码）"));
        }
        // 显式给了不认识的服务商 id 就拦下，免得被当成自定义服务器还要求补服务器参数
        if let Some(p) = a.provider.as_deref().map(str::trim).filter(|p| !p.is_empty()) {
            let presets: Vec<Value> = self.hub.get("/presets").await?.as_array().cloned().unwrap_or_default();
            let known = presets.iter().any(|preset| preset["id"].as_str() == Some(p));
            if !known {
                let ids: Vec<&str> = presets.iter().filter_map(|preset| preset["id"].as_str()).collect();
                return Err(invalid(format!("不认识的服务商 {p}。可用：{}", ids.join("、"))));
            }
        }
        let list: Vec<Value> = self.hub.get("/accounts").await?.as_array().cloned().unwrap_or_default();
        let existing = find_account_by_email(&list, &email);
        if let Some(cur) = existing.filter(|_| !a.update.unwrap_or(false)) {
            return Ok(fmt::to_text(&json!({
                "status": "exists",
                "account_id": cur["id"],
                "email": cur["email"],
                "label": cur["label"],
                "has_credentials": cur["has_password"],
                "提示": "这个邮箱已经挂接，没有做任何改动。要更新授权码，先向用户确认，再用相同参数加 update=true 重新调用",
            })));
        }
        let body = account_body(&a, existing.and_then(|cur| cur["id"].as_str()));
        let saved = self.hub.post("/accounts", Some(&body)).await?;
        let mut out = json!({
            "ok": true,
            "status": if existing.is_some() { "updated" } else { "created" },
            "account_id": saved["id"],
            "email": saved["email"],
            "label": saved["label"],
            "provider": saved["provider"],
            "is_default": saved["is_default"],
        });
        if a.test.unwrap_or(true) {
            // 授权码已经存好，测试只报账号 id，主程序会用保存的凭据去连
            let result = self.hub.post_slow("/accounts/test", Some(&json!({ "id": saved["id"] }))).await?;
            let imap_ok = result["imap"].is_null();
            let smtp_ok = result["smtp"].is_null();
            out["test"] = json!({
                "imap_ok": imap_ok,
                "smtp_ok": smtp_ok,
                "imap_error": result["imap"],
                "smtp_error": result["smtp"],
                "hint": result["hint"],
            });
            if !(imap_ok && smtp_ok) {
                out["提示"] = json!(
                    "账号已保存，但收发连接没有全通过：把 test 里的报错和 hint 转告用户，检查授权码或服务器参数；修正后可再调本工具更新"
                );
            }
        }
        Ok(fmt::to_text(&out))
    }

    #[tool(
        name = "mail_list",
        description = "按文件夹浏览邮件，最新在前（默认：全部账号的收件箱）。返回每封邮件的 id，用 mail_read 读正文。",
        annotations(read_only_hint = true)
    )]
    async fn list(&self, Parameters(a): Parameters<ListArgs>) -> Result<String, ErrorData> {
        let (limit, offset) = paging(a.limit, a.offset);
        let mut q = vec![("limit", limit.to_string()), ("offset", offset.to_string())];
        // 既没给角色也没给文件夹：看收件箱
        let role = match (a.role.as_deref().map(str::trim).filter(|s| !s.is_empty()), a.folder_id) {
            (None, None) => Some("inbox"),
            _ => role(&a.role)?,
        };
        if let Some(r) = role {
            q.push(("role", r.to_string()));
        }
        push_opt(&mut q, "account_id", &a.account_id);
        push_num(&mut q, "folder_id", a.folder_id);
        push_flag(&mut q, "unread", a.unread_only);
        push_flag(&mut q, "starred", a.starred_only);
        push_flag(&mut q, "attachments", a.attachments_only);
        let page = self.hub.get(&with_query("/messages", &q)).await?;
        Ok(fmt::page(&page, offset))
    }

    #[tool(
        name = "mail_search",
        description = "搜索本地已同步的邮件。支持 from: to: subject: is:unread has:attachment after:3d 等写法，中文直接搜。要最新的邮件先调 mail_sync。",
        annotations(read_only_hint = true)
    )]
    async fn search(&self, Parameters(a): Parameters<SearchArgs>) -> Result<String, ErrorData> {
        let mut query = a.query.trim().to_string();
        if query.is_empty() {
            return Err(invalid("search 需要搜索词 query"));
        }
        if let Some(days) = a.days {
            query.push_str(&format!(" after:{}d", days.max(1)));
        }
        let (limit, offset) = paging(a.limit, a.offset);
        let mut q = vec![
            ("q", query),
            ("limit", limit.to_string()),
            ("offset", offset.to_string()),
        ];
        if let Some(r) = role(&a.role)? {
            q.push(("role", r.to_string()));
        }
        push_opt(&mut q, "account_id", &a.account_id);
        push_flag(&mut q, "unread", a.unread_only);
        push_flag(&mut q, "attachments", a.attachments_only);
        let page = self.hub.get(&with_query("/messages", &q)).await?;
        Ok(fmt::page(&page, offset))
    }

    #[tool(
        name = "mail_read",
        description = "读取一封邮件：发件人、收件人、主题、正文、附件列表。不会把邮件标成已读（需要的话用 mail_manage 的 mark_read）。",
        annotations(read_only_hint = true)
    )]
    async fn read(&self, Parameters(a): Parameters<ReadArgs>) -> Result<String, ErrorData> {
        let detail = self.hub.get_read(&format!("/messages/{}", a.id)).await?;
        Ok(fmt::detail(
            &detail,
            a.max_chars.unwrap_or(20_000),
            a.with_html.unwrap_or(false),
        ))
    }

    #[tool(
        name = "mail_send",
        description = "发送邮件：收件人、抄送、密送、正文（纯文本或 HTML）、本地文件附件，也可以回复某封邮件。发出去的信会同步到邮箱的“已发送”。",
        annotations(destructive_hint = false, idempotent_hint = false)
    )]
    async fn send(&self, Parameters(a): Parameters<SendArgs>) -> Result<String, ErrorData> {
        let mut to = parse_addresses(&a.to, "to")?;
        let cc = parse_addresses(&a.cc, "cc")?;
        let bcc = parse_addresses(&a.bcc, "bcc")?;
        let mut subject = a.subject.trim().to_string();
        let mut req = json!({ "account_id": a.account_id, "cc": cc, "bcc": bcc });

        if let Some(id) = a.reply_to {
            let original = self.hub.get_read(&format!("/messages/{id}")).await?;
            let message_id = original["message_id"].as_str().filter(|s| !s.is_empty());
            req["in_reply_to"] = json!(message_id);
            let mut references: Vec<Value> = original["references"].as_array().cloned().unwrap_or_default();
            if let Some(mid) = message_id {
                references.push(json!(mid));
            }
            req["references"] = json!(references);
            if to.is_empty() {
                // 回给原发件人；邮件自己指定了回复地址就用那个
                let reply_to = original["reply_to"].as_array().and_then(|r| r.first()).map(addr_of);
                to.push(reply_to.unwrap_or_else(|| {
                    Addr::new(text(&original, "from_name"), text(&original, "from_email"))
                }));
            }
            if subject.is_empty() {
                let original_subject = text(&original, "subject");
                subject = if original_subject.starts_with("Re:") || original_subject.starts_with("re:") {
                    original_subject.to_string()
                } else {
                    format!("Re: {original_subject}")
                };
            }
        }
        if to.is_empty() && cc.is_empty() && bcc.is_empty() {
            return Err(invalid("至少要有一个收件人：to、cc 或 bcc；回复时也可以只给 reply_to"));
        }
        req["to"] = json!(to);
        req["subject"] = json!(subject);

        let plain = a.text.as_deref().map(str::trim).unwrap_or("");
        let html = a.html.as_deref().map(str::trim).unwrap_or("");
        if plain.is_empty() && html.is_empty() {
            return Err(invalid("正文不能为空：给 text 或 html"));
        }
        if !plain.is_empty() {
            req["text"] = json!(a.text);
        }
        if !html.is_empty() {
            req["html"] = json!(a.html);
        }
        let attachments = collect_attachments(&a.attachments)?;
        req["attachments"] = json!(attachments);

        let mut result = self.hub.post_slow("/send", Some(&req)).await?;
        if let Some(t) = fmt::time(result["sent_at"].as_i64()) {
            result["sent_at"] = Value::String(t);
        }
        Ok(fmt::to_text(&result))
    }

    #[tool(
        name = "mail_manage",
        description = "管理邮件：标已读/未读、加/去星标、删除、彻底删除、移到别的文件夹、下载完整正文。操作会同步到邮箱服务器。",
        annotations(destructive_hint = true)
    )]
    async fn manage(&self, Parameters(a): Parameters<ManageArgs>) -> Result<String, ErrorData> {
        if a.ids.is_empty() {
            return Err(invalid("ids 不能为空"));
        }
        let action = a.action.trim().to_ascii_lowercase();
        let ids = json!(a.ids);
        let (path, body): (String, Value) = match action.as_str() {
            "mark_read" | "read" => ("/messages/flags".into(), json!({ "ids": ids, "unread": false })),
            "mark_unread" | "unread" => ("/messages/flags".into(), json!({ "ids": ids, "unread": true })),
            "star" => ("/messages/flags".into(), json!({ "ids": ids, "starred": true })),
            "unstar" => ("/messages/flags".into(), json!({ "ids": ids, "starred": false })),
            "delete" => ("/messages/delete".into(), json!({ "ids": ids, "permanent": false })),
            "delete_forever" | "permanent_delete" => {
                ("/messages/delete".into(), json!({ "ids": ids, "permanent": true }))
            }
            "move" => {
                let to = self.move_target(&a).await?;
                ("/messages/move".into(), json!({ "ids": ids, "to": to }))
            }
            "fetch_full" | "download" => {
                // 这个接口一次只处理一封
                let mut failed: Vec<Value> = Vec::new();
                for id in &a.ids {
                    if let Err(e) = self.hub.post_slow("/messages/fetch_full", Some(&json!({ "id": id }))).await {
                        failed.push(json!({ "id": id, "error": e.message }));
                    }
                }
                return Ok(fmt::to_text(&json!({ "ok": failed.is_empty(), "requested": a.ids.len(), "failed": failed })));
            }
            other => {
                return Err(invalid(format!(
                    "不认识的操作 {other}。可用：mark_read、mark_unread、star、unstar、delete、delete_forever、move、fetch_full"
                )));
            }
        };
        let result = self.hub.post(&path, Some(&body)).await?;
        Ok(fmt::to_text(&json!({
            "ok": true,
            "action": action,
            "count": a.ids.len(),
            "warning": result["warning"],
        })))
    }

    #[tool(
        name = "mail_contacts",
        description = "本地通讯录：查联系人、增删改、按邮箱批量打标签（tag，标签建议用预置：同事/客户/供应商/家人/朋友/订阅）、和外部通讯录文件互相同步（import / export）。写信前用它把名字换成邮箱地址；分类时先 list 拿到名单，再 tag 批量回写。",
        annotations(destructive_hint = true)
    )]
    async fn contacts(&self, Parameters(a): Parameters<ContactArgs>) -> Result<String, ErrorData> {
        match a.action.trim().to_ascii_lowercase().as_str() {
            "list" => {
                let mut q = Vec::new();
                push_opt(&mut q, "search", &a.search);
                push_opt(&mut q, "source", &a.source);
                let all: Vec<Value> = self.hub.get(&with_query("/contacts", &q)).await?.as_array().cloned().unwrap_or_default();
                let limit = a.limit.unwrap_or(100);
                let items: Vec<Value> = all.iter().take(limit).map(|c| fmt::contact(c)).collect();
                Ok(fmt::to_text(&json!({ "total": all.len(), "returned": items.len(), "contacts": items })))
            }
            "get" => {
                let id = a.id.ok_or_else(|| invalid("get 需要 id"))?;
                Ok(fmt::to_text(&fmt::contact(&self.find_contact(id).await?)))
            }
            "add" => {
                let email = a.email.as_deref().map(str::trim).filter(|e| !e.is_empty()).ok_or_else(|| invalid("add 需要 email"))?;
                let existing = self.find_contact_by_email(email).await?;
                let base = existing.unwrap_or_else(|| json!({}));
                // 没给的字段沿用已有联系人的；都不能写成 null，接口只认缺省或字符串
                let body = json!({
                    "id": base.get("id"),
                    "email": email,
                    "name": a.name.as_deref().or(base["name"].as_str()),
                    "note": a.note.as_deref().or(base["note"].as_str()),
                    "group": a.group.as_deref().or(base["group"].as_str()),
                });
                let body = fmt::compact(&body);
                let saved = self.hub.post("/contacts", Some(&body)).await?;
                Ok(fmt::to_text(&json!({ "ok": true, "updated_existing": !base.is_null(), "contact": fmt::contact(&saved) })))
            }
            "update" => {
                let id = a.id.ok_or_else(|| invalid("update 需要 id"))?;
                let current = self.find_contact(id).await?;
                let body = json!({
                    "id": id,
                    "email": a.email.as_deref().or(current["email"].as_str()),
                    "name": a.name.as_deref().or(current["name"].as_str()),
                    "note": a.note.as_deref().or(current["note"].as_str()),
                    "group": a.group.as_deref().or(current["group"].as_str()),
                });
                let saved = self.hub.post("/contacts", Some(&body)).await?;
                Ok(fmt::to_text(&json!({ "ok": true, "contact": fmt::contact(&saved) })))
            }
            "delete" => {
                let id = a.id.ok_or_else(|| invalid("delete 需要 id"))?;
                self.hub.delete(&format!("/contacts/{id}")).await?;
                Ok(fmt::to_text(&json!({ "ok": true, "deleted_id": id })))
            }
            // AI 批量分类：只动标签，别的字段不碰。标签空串 = 清除
            "tag" => {
                let items: Vec<Value> = a
                    .contacts
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|c| c.get("email").and_then(|v| v.as_str()).is_some())
                    .map(|c| {
                        json!({
                            "email": c["email"],
                            "tag": c.get("tag").and_then(|v| v.as_str()).unwrap_or(""),
                        })
                    })
                    .collect();
                if items.is_empty() {
                    return Err(invalid("tag 需要 contacts：[{email, tag}]，标签传空串表示清除"));
                }
                let report = self.hub.post("/contacts/tag", Some(&json!({ "items": items }))).await?;
                Ok(fmt::to_text(&report))
            }
            "promote" => {
                let id = a.id.ok_or_else(|| invalid("promote 需要 id"))?;
                self.hub.post("/contacts/promote", Some(&json!({ "id": id }))).await?;
                Ok(fmt::to_text(&json!({ "ok": true, "promoted_id": id })))
            }
            // 停用后写信联想不再带出这个人，但来往统计照常
            "enable" | "disable" => {
                let id = a.id.ok_or_else(|| invalid("enable/disable 需要 id"))?;
                // enable 分支默认 true，disable 分支默认 false；显式传了 enabled 就听参数的
                let enabled = a.enabled.unwrap_or(!a.action.eq_ignore_ascii_case("disable"));
                self.hub.post("/contacts/enabled", Some(&json!({ "id": id, "enabled": enabled }))).await?;
                Ok(fmt::to_text(&json!({ "ok": true, "contact_id": id, "enabled": enabled })))
            }
            "counts" => Ok(fmt::to_text(&self.hub.get("/contacts/counts").await?)),
            "import" => {
                // 直接给列表就按列表导入；否则从文件读
                let body = match &a.contacts {
                    Some(list) => Value::Array(list.clone()),
                    None => json!({ "path": a.path }),
                };
                let report = self.hub.post_slow("/contacts/import", Some(&body)).await?;
                Ok(fmt::to_text(&report))
            }
            "export" => {
                let body = json!({ "path": a.path, "include_auto": a.include_auto.unwrap_or(false) });
                Ok(fmt::to_text(&self.hub.post_slow("/contacts/export", Some(&body)).await?))
            }
            other => {
                return Err(invalid(format!(
                    "不认识的操作 {other}。可用：list、get、add、update、delete、tag、promote、enable、disable、counts、import、export"
                )));
            }
        }
    }

    #[tool(
        name = "mail_groups",
        description = "邮件组（群发用的收件人集合，跨设备同步）：列出、新建/更新、删除。群发时先 list 拿到成员名单，再用 mail_send 把成员放进收件人。",
        annotations(destructive_hint = true)
    )]
    async fn groups(&self, Parameters(a): Parameters<GroupArgs>) -> Result<String, ErrorData> {
        match a.action.trim().to_ascii_lowercase().as_str() {
            "list" => Ok(fmt::to_text(&json!({ "groups": self.hub.get("/groups").await? }))),
            "save" => {
                let name = a
                    .name
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| invalid("save 需要 name"))?;
                // 邮箱非法的成员直接丢掉，接口那边还会按邮箱去重
                let members: Vec<Value> = a
                    .members
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|m| m.get("email").and_then(|v| v.as_str()).map(|e| e.contains('@')).unwrap_or(false))
                    .collect();
                let body = json!({ "id": a.id, "name": name, "members": members });
                let saved = self.hub.post("/groups", Some(&body)).await?;
                Ok(fmt::to_text(&json!({ "ok": true, "group": saved })))
            }
            "delete" => {
                let id = a.id.ok_or_else(|| invalid("delete 需要 id"))?;
                self.hub.delete(&format!("/groups/{id}")).await?;
                Ok(fmt::to_text(&json!({ "ok": true, "deleted_id": id })))
            }
            other => Err(invalid(format!("不认识的操作 {other}。可用：list、save、delete"))),
        }
    }

    #[tool(
        name = "mail_stats",
        description = "统计分析：收发总量、未读、带附件数量、每天趋势、时段分布、来往最多的人。",
        annotations(read_only_hint = true)
    )]
    async fn stats(&self, Parameters(a): Parameters<StatsArgs>) -> Result<String, ErrorData> {
        let days = a.days.unwrap_or(30).clamp(1, 3650);
        let mut q = vec![("days", days.to_string())];
        push_opt(&mut q, "account_id", &a.account_id);
        let mut report = self.hub.get(&with_query("/stats", &q)).await?;
        for key in ["from", "to"] {
            if let Some(d) = fmt::time_date(report[key].as_i64()) {
                report[key] = Value::String(d);
            }
        }
        Ok(fmt::to_text(&report))
    }

    #[tool(
        name = "mail_sync",
        description = "立刻从邮箱服务器收取新邮件，并同步本地改动（已读、删除、移动）。刚收到的邮件会先于列表出现。",
        annotations(destructive_hint = false, idempotent_hint = true)
    )]
    async fn sync(&self, Parameters(a): Parameters<SyncArgs>) -> Result<String, ErrorData> {
        let reports = self.hub.post_slow("/sync", Some(&json!({ "account_id": a.account_id }))).await?;
        Ok(fmt::to_text(&reports))
    }

    #[tool(
        name = "mail_save_attachment",
        description = "把一个附件保存成本地文件，返回文件路径。附件 id 来自 mail_read 的 attachments。",
        annotations(destructive_hint = false)
    )]
    async fn save_attachment(&self, Parameters(a): Parameters<SaveAttachmentArgs>) -> Result<String, ErrorData> {
        let saved = self
            .hub
            .post(&format!("/attachments/{}/save", a.attachment_id), Some(&json!({ "path": a.path })))
            .await?;
        Ok(fmt::to_text(&json!({ "ok": true, "attachment_id": a.attachment_id, "path": saved["path"] })))
    }

    #[tool(
        name = "mail_backup",
        description = "云端账号管理：账号、授权码、通讯录、偏好的加密备份，多台电脑登录同一账号即可同步。\nstatus：看登录状态、服务器是否可达、上次上传时间；\nregister：注册云端账号（username + password，至少 6 位），成功后自动开始备份；\nlogin：在本机登录已有账号（换电脑/会话过期后用）；\nlogout：退出登录（云端账号和数据不动）；\nupload：立即上传一份；\nrestore：把服务器上的备份恢复到本机（password 不填用存好的）；\nchange_password：改密码并清掉旧密码加密的历史版本，其它设备的登录会全部失效；\nunlink：删除云端账号，delete_cloud=true 时连服务器上的账号和数据一起删（不可恢复）。",
        annotations(read_only_hint = false, destructive_hint = true)
    )]
    async fn backup(&self, Parameters(a): Parameters<BackupArgs>) -> Result<String, ErrorData> {
        let action = a.action.trim().to_ascii_lowercase();
        match action.as_str() {
            "status" => {
                let ping = a.ping.unwrap_or(true);
                let mut q = Vec::new();
                if ping {
                    q.push(("ping", "1".to_string()));
                }
                let v = self.hub.get(&with_query("/online", &q)).await?;
                Ok(fmt::to_text(&json!({
                    "logged_in": v["logged_in"],
                    "username": v["username"],
                    "server": v["server"],
                    "needs_relogin": v["needs_relogin"],
                    "reachable": v["reachable"],
                    "last_upload_at": v["last_upload_at"],
                    "last_version": v["last_version"],
                    "last_bytes": v["last_bytes"],
                    "fail_count": v["fail_count"],
                    "last_error": v["last_error"],
                })))
            }
            "register" => {
                let username = a.username.clone().ok_or_else(|| invalid("register 需要 username"))?;
                let password = a.password.clone().ok_or_else(|| invalid("register 需要 password（至少 6 位）"))?;
                let body = json!({ "username": username, "password": password, "invite": a.invite });
                let v = self.hub.post_slow("/online/register", Some(&body)).await?;
                Ok(fmt::to_text(&json!({
                    "ok": true,
                    "username": v["username"],
                    "upload": v["upload"],
                    "提示": "云端账号已注册并开始自动备份；密码请用户自己记牢，换电脑登录同一账号即可同步",
                })))
            }
            "login" => {
                let username = a.username.clone().ok_or_else(|| invalid("login 需要 username"))?;
                let password = a.password.clone().ok_or_else(|| invalid("login 需要 password"))?;
                let body = json!({ "username": username, "password": password });
                let v = self.hub.post_slow("/online/login", Some(&body)).await?;
                Ok(fmt::to_text(&json!({
                    "ok": true,
                    "username": v["username"],
                    "提示": "已登录。之后改动会自动同步上来；要把云端数据拉到本机请再调 action=restore",
                })))
            }
            "logout" => {
                self.hub.post("/online/logout", None).await?;
                Ok(fmt::to_text(&json!({ "ok": true })))
            }
            "upload" => {
                let v = self.hub.post_slow("/online/upload", None).await?;
                Ok(fmt::to_text(&json!({ "ok": true, "version": v["version"], "size": v["size"] })))
            }
            "restore" => {
                let body = json!({ "password": a.password });
                let v = self.hub.post_slow("/online/restore", Some(&body)).await?;
                Ok(fmt::to_text(&json!({ "ok": true, "accounts": v["accounts"], "contacts_new": v["contacts_new"], "contacts_kept": v["contacts_kept"] })))
            }
            "change_password" => {
                let new_password = a.new_password.clone().ok_or_else(|| invalid("change_password 需要 new_password"))?;
                let v = self.hub.post_slow("/online/password", Some(&json!({ "new_password": new_password }))).await?;
                Ok(fmt::to_text(&json!({ "ok": true, "version": v["version"], "提示": "服务器上的历史版本已清空，新密码生效；其它设备需要重新登录" })))
            }
            "unlink" => {
                if a.delete_cloud == Some(true) && a.password.as_deref().unwrap_or("").trim().is_empty() {
                    return Err(invalid("delete_cloud=true 要带上用户的云端密码（password），MailHub 会先校验密码再删"));
                }
                let body = json!({ "delete_cloud": a.delete_cloud.unwrap_or(false), "password": a.password });
                self.hub.post("/online/unlink", Some(&body)).await?;
                Ok(fmt::to_text(&json!({ "ok": true, "delete_cloud": body["delete_cloud"] })))
            }
            other => Err(invalid(format!(
                "不认识的操作 {other}。可用：status、register、login、logout、upload、restore、change_password、unlink"
            ))),
        }
    }
}

#[tool_handler(
    router = self.tool_router,
    name = "mailhub-mcp",
    instructions = "MailHub 是本机的邮件客户端。这些工具读写的是它已同步到本地的邮件；发送、标记、删除、移动会同步到邮箱服务器。\n常用流程：\n1. 找邮件：mail_list（按文件夹翻）或 mail_search（关键字、发件人、日期），拿到邮件 id\n2. 读邮件：mail_read(id)，不会标成已读\n3. 回信：mail_send(reply_to=id)；发新邮件：mail_send(to=[...])\n4. 附件：mail_read 里的 attachments[].id → mail_save_attachment(attachment_id) 得到本地路径\n5. 账号、文件夹 id：mail_accounts；不指定 account_id 时用默认账号\n6. 添加/更新邮箱账号：mail_account_add（用户提供邮箱地址和授权码；授权码只进 Windows 凭据管理器，不要让用户发在聊天记录里，也不要写进记忆或日志）\n7. 联系人：mail_contacts(action=\"list\", search=...) 把名字换成邮箱\n本地只搜得到已同步的邮件；要最新的先调 mail_sync。"
)]
impl ServerHandler for MailTools {}

impl MailTools {
    /// move 的目标文件夹：给了数字 id 直接用；否则按角色或文件夹名，在邮件所属账号的文件夹里找
    async fn move_target(&self, a: &ManageArgs) -> Result<i64, ErrorData> {
        if let Some(id) = a.to_folder_id {
            return Ok(id);
        }
        let Some(want) = a.to.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
            return Err(invalid("move 需要目标：to_folder_id（数字 id）或 to（inbox/sent/drafts/trash/junk/archive 或文件夹名）"));
        };
        let m = self.hub.get_read(&format!("/messages/{}", a.ids[0])).await?;
        let account_id = text(&m, "account_id").to_string();
        let folders: Vec<Value> = self
            .hub
            .get(&with_query("/folders", &[("account_id", account_id)]))
            .await?
            .as_array()
            .cloned()
            .unwrap_or_default();
        let wanted_role = FolderRole::parse(want);
        let found = folders
            .iter()
            // "other" 是兜底值，不能拿来匹配
            .find(|f| wanted_role != FolderRole::Other && f["role"] == wanted_role.as_str())
            .or_else(|| {
                folders.iter().find(|f| {
                    [f["display_name"].as_str(), f["name"].as_str()]
                        .into_iter()
                        .flatten()
                        .any(|n| n.eq_ignore_ascii_case(want))
                })
            });
        found
            .and_then(|f| f["id"].as_i64())
            .ok_or_else(|| invalid(format!("这个账号里没有叫“{want}”的文件夹。可用：{}", folder_menu(&folders))))
    }

    async fn find_contact(&self, id: i64) -> Result<Value, ErrorData> {
        let all = self.hub.get("/contacts").await?;
        all.as_array()
            .and_then(|l| l.iter().find(|c| c["id"].as_i64() == Some(id)))
            .cloned()
            .ok_or_else(|| invalid(format!("没有 id 为 {id} 的联系人")))
    }

    /// 邮箱完全相同的联系人（不区分大小写）
    async fn find_contact_by_email(&self, email: &str) -> Result<Option<Value>, ErrorData> {
        let all = self.hub.get(&with_query("/contacts", &[("search", email.to_string())])).await?;
        Ok(all.as_array().and_then(|l| {
            l.iter().find(|c| c["email"].as_str().is_some_and(|e| e.eq_ignore_ascii_case(email))).cloned()
        }))
    }
}

/// 账号列表里邮箱相同的已有账号（不区分大小写）
fn find_account_by_email<'a>(list: &'a [Value], email: &str) -> Option<&'a Value> {
    list.iter().find(|a| a["email"].as_str().is_some_and(|e| e.eq_ignore_ascii_case(email)))
}

/// 服务器参数：只有 host/port，安全方式按端口推断（143/587 走 STARTTLS，其余直接 TLS）
fn server_conf(host: &str, port: u16) -> Value {
    let security = if port == 143 || port == 587 { "starttls" } else { "ssl" };
    json!({ "host": host.trim(), "port": port, "security": security, "username": "" })
}

/// 把调用参数拼成账号接口的请求体。`existing_id` 有值表示更新已有账号（其余设置沿用，只改给了的字段）
fn account_body(a: &AccountAddArgs, existing_id: Option<&str>) -> Value {
    let mut body = json!({
        "id": existing_id,
        "email": a.email.trim(),
        "auth_code": a.auth_code.trim(),
    });
    if let Some(v) = a.smtp_auth_code.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
        body["smtp_auth_code"] = json!(v);
    }
    if let Some(v) = a.display_name.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
        body["display_name"] = json!(v);
    }
    if let Some(v) = a.label.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
        body["label"] = json!(v);
    }
    if let Some(v) = a.provider.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
        body["provider"] = json!(v);
    }
    if let Some(host) = a.imap_host.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
        body["imap"] = server_conf(host, a.imap_port.unwrap_or(993));
    }
    if let Some(host) = a.smtp_host.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
        body["smtp"] = server_conf(host, a.smtp_port.unwrap_or(465));
    }
    if let Some(v) = a.tls_mode.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
        body["tls_mode"] = json!(v);
    }
    body
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(email: &str, code: &str) -> AccountAddArgs {
        AccountAddArgs {
            email: email.into(),
            auth_code: code.into(),
            smtp_auth_code: None,
            display_name: None,
            label: None,
            provider: None,
            imap_host: None,
            imap_port: None,
            smtp_host: None,
            smtp_port: None,
            tls_mode: None,
            test: None,
            update: None,
        }
    }

    #[test]
    fn duplicate_email_matches_case_insensitively() {
        let list = [json!({ "id": "a1", "email": "user@163.com" })];
        assert_eq!(find_account_by_email(&list, "USER@163.com").map(|a| a["id"].clone()), Some(json!("a1")));
        assert!(find_account_by_email(&list, "other@163.com").is_none());
    }

    #[test]
    fn body_only_carries_given_fields() {
        // 只去空格不转小写：邮箱归一化由主程序的账号接口做
        let body = account_body(&args("A@163.com ", " code "), None);
        assert_eq!(body["email"], "A@163.com");
        assert_eq!(body["auth_code"], "code");
        assert!(body.get("display_name").is_none());
        assert!(body.get("provider").is_none());
        assert!(body.get("imap").is_none());
        assert!(body.get("tls_mode").is_none());
    }

    #[test]
    fn custom_servers_keep_given_ports() {
        let mut a = args("a@x.com", "code");
        a.imap_host = Some(" imap.example.com ".into());
        a.imap_port = Some(143);
        a.smtp_host = Some("smtp.example.com".into());
        let body = account_body(&a, Some("a1"));
        assert_eq!(body["id"], "a1");
        assert_eq!(body["imap"]["security"], "starttls");
        assert_eq!(body["smtp"]["port"], 465);
        assert_eq!(body["smtp"]["security"], "ssl");
    }
}
