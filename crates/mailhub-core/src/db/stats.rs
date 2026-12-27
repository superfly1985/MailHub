//! 统计分析：给界面和 MCP 的 `mail_stats` 用，全部是本地 SQL 聚合。

use chrono::{Duration as ChronoDuration, TimeZone};

use crate::db::Store;
use crate::error::Result;
use crate::model::{DayStat, SenderStat, StatsReport};

// "收到的"= 非已发送、非草稿、非已删除文件夹里的邮件
const RECEIVED: &str = "f.role NOT IN ('sent', 'drafts', 'trash')";

impl Store {
    pub fn stats(&self, days: u32, account_id: Option<&str>) -> Result<StatsReport> {
        let days = days.clamp(1, 3650);
        let now = chrono::Local::now();
        let today = now.date_naive();
        let from_date = today - ChronoDuration::days(days as i64 - 1);
        let from = chrono::Local
            .from_local_datetime(&from_date.and_hms_opt(0, 0, 0).unwrap())
            .earliest()
            .map(|t| t.timestamp())
            .unwrap_or(0);
        let to = now.timestamp();
        let acc = account_id.filter(|a| !a.is_empty() && *a != "all");
        let conn = self.lock();

        let scope = "m.date >= ?1 AND m.date <= ?2 AND (?3 IS NULL OR m.account_id = ?3)";
        let args: Vec<Box<dyn rusqlite::types::ToSql>> = vec![
            Box::new(from),
            Box::new(to),
            Box::new(acc.map(|a| a.to_string())),
        ];
        let run = |sql: &str| -> Result<i64> {
            let v: i64 = conn.query_row(
                sql,
                rusqlite::params_from_iter(args.iter().map(|a| a.as_ref())),
                |r| r.get(0),
            )?;
            Ok(v)
        };
        let base = "FROM messages m JOIN folders f ON f.id = m.folder_id";

        let received = run(&format!(
            "SELECT COUNT(*) {base} WHERE {scope} AND {RECEIVED}"
        ))?;
        let sent = run(&format!(
            "SELECT COUNT(*) {base} WHERE {scope} AND f.role = 'sent'"
        ))?;
        let unread = run(&format!(
            "SELECT COUNT(*) {base} WHERE {scope} AND m.unread = 1 AND f.role NOT IN ('trash', 'junk', 'drafts')"
        ))?;
        let unread_inbox = run(&format!(
            "SELECT COUNT(*) {base} WHERE {scope} AND m.unread = 1 AND f.role = 'inbox'"
        ))?;
        let with_attachments = run(&format!(
            "SELECT COUNT(*) {base} WHERE {scope} AND {RECEIVED} AND m.has_attachments = 1"
        ))?;
        let attachment_count = run(&format!(
            "SELECT COALESCE(SUM(m.attachment_count), 0) {base} WHERE {scope} AND {RECEIVED}"
        ))?;

        // 按天统计（本地时区）
        let mut stmt = conn.prepare(&format!(
            "SELECT date(m.date, 'unixepoch', 'localtime') AS d, \
                    SUM(CASE WHEN {RECEIVED} THEN 1 ELSE 0 END), \
                    SUM(CASE WHEN f.role = 'sent' THEN 1 ELSE 0 END) \
             {base} WHERE {scope} GROUP BY d"
        ))?;
        let per_day_raw: Vec<(String, i64, i64)> = stmt
            .query_map(
                rusqlite::params_from_iter(args.iter().map(|a| a.as_ref())),
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let map: std::collections::HashMap<String, (i64, i64)> = per_day_raw
            .into_iter()
            .map(|(d, r, s)| (d, (r, s)))
            .collect();
        let mut per_day = Vec::with_capacity(days as usize);
        for i in (0..days as i64).rev() {
            let d = today - ChronoDuration::days(i);
            let key = d.format("%Y-%m-%d").to_string();
            let (r, s) = map.get(&key).copied().unwrap_or((0, 0));
            per_day.push(DayStat {
                date: key,
                received: r,
                sent: s,
            });
        }

        // 活跃发件人
        let mut stmt = conn.prepare(&format!(
            "SELECT MAX(m.from_name), m.from_email, COUNT(*), SUM(m.unread) \
             {base} WHERE {scope} AND {RECEIVED} AND m.from_email <> '' \
             GROUP BY lower(m.from_email) ORDER BY COUNT(*) DESC LIMIT 10"
        ))?;
        let top_senders: Vec<SenderStat> = stmt
            .query_map(
                rusqlite::params_from_iter(args.iter().map(|a| a.as_ref())),
                |r| {
                    Ok(SenderStat {
                        name: r.get::<_, Option<String>>(0)?.unwrap_or_default(),
                        email: r.get(1)?,
                        count: r.get(2)?,
                        unread: r.get::<_, Option<i64>>(3)?.unwrap_or(0),
                    })
                },
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;

        let mut by_hour = vec![0i64; 24];
        let mut by_weekday = vec![0i64; 7];
        let mut stmt = conn.prepare(&format!(
            "SELECT CAST(strftime('%H', m.date, 'unixepoch', 'localtime') AS INTEGER), \
                    CAST(strftime('%w', m.date, 'unixepoch', 'localtime') AS INTEGER), COUNT(*) \
             {base} WHERE {scope} AND {RECEIVED} \
             GROUP BY strftime('%H', m.date, 'unixepoch', 'localtime'), \
                      strftime('%w', m.date, 'unixepoch', 'localtime')"
        ))?;
        let rows: Vec<(i64, i64, i64)> = stmt
            .query_map(
                rusqlite::params_from_iter(args.iter().map(|a| a.as_ref())),
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (h, w, c) in rows {
            if let Some(slot) = by_hour.get_mut(h as usize) {
                *slot += c;
            }
            // strftime('%w') 周日=0；换成周一开头的下标
            let idx = (w + 6) % 7;
            if let Some(slot) = by_weekday.get_mut(idx as usize) {
                *slot += c;
            }
        }

        Ok(StatsReport {
            days,
            from,
            to,
            received,
            sent,
            unread,
            unread_inbox,
            with_attachments,
            attachment_count,
            per_day,
            top_senders,
            by_hour,
            by_weekday,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::now;
    use crate::model::*;

    #[test]
    fn aggregates_by_role() {
        let store = Store::open_memory().unwrap();
        let acc = Account {
            id: "a1".into(),
            email: "me@163.com".into(),
            display_name: "我".into(),
            label: "me".into(),
            provider: "163".into(),
            imap: ServerConf::default(),
            smtp: ServerConf::default(),
            tls_mode: TlsMode::Strict,
            is_default: true,
            enabled: true,
            poll_interval_secs: 60,
            idle_enabled: true,
            initial_sync_days: 90,
            sort: 0,
            created_at: now(),
        };
        store.insert_account(&acc).unwrap();
        let inbox = store
            .upsert_folder("a1", "INBOX", "INBOX", FolderRole::Inbox, "/", 0)
            .unwrap();
        let sent = store
            .upsert_folder("a1", "&XfJT0ZAB-", "已发送", FolderRole::Sent, "/", 1)
            .unwrap();
        // 分桶按本地日期。原来固定 now()-3600，刚过午夜的第一小时会落到昨天，
        // per_day[6] 断言就挂（2026-12-28 凌晨真实踩过）。落点改今天正午；
        // 凌晨正午还没到就直接用当前时刻，保证既在今天又不超出统计上限。
        let now_ts = now();
        let noon = chrono::Local
            .from_local_datetime(
                &chrono::Local::now()
                    .date_naive()
                    .and_hms_opt(12, 0, 0)
                    .unwrap(),
            )
            .single()
            .map(|dt| dt.timestamp());
        let t = match noon {
            Some(v) if v <= now_ts => v,
            _ => now_ts,
        };
        for (folder, from, unread, att) in [
            (inbox, "a@x.com", true, true),
            (inbox, "a@x.com", false, false),
            (inbox, "b@x.com", true, false),
            (sent, "me@163.com", false, false),
        ] {
            let mut m = crate::db::NewMessage {
                account_id: "a1".into(),
                folder_id: folder,
                uid: None,
                message_id: Some(format!("{from}-{unread}-{att}")),
                from: crate::address::Addr::new("", from),
                date: t,
                unread,
                has_attachments: att,
                attachment_count: att as i32,
                ..Default::default()
            };
            if folder == inbox {
                m.uid = Some(t as u32 + unread as u32 * 10 + att as u32 * 100 + from.len() as u32);
            }
            store.upsert_message(&m).unwrap();
        }
        let s = store.stats(7, None).unwrap();
        assert_eq!(s.received, 3);
        assert_eq!(s.sent, 1);
        assert_eq!(s.unread, 2);
        assert_eq!(s.unread_inbox, 2);
        assert_eq!(s.with_attachments, 1);
        assert_eq!(s.attachment_count, 1);
        assert_eq!(s.per_day.len(), 7);
        assert_eq!(s.per_day[6].received, 3);
        assert_eq!(s.per_day[6].sent, 1);
        assert_eq!(s.top_senders[0].email, "a@x.com");
        assert_eq!(s.top_senders[0].count, 2);
        assert_eq!(s.by_hour.iter().sum::<i64>(), 3);
        assert_eq!(s.by_weekday.iter().sum::<i64>(), 3);
    }
}
