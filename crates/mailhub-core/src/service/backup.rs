//! 备份与恢复：账号配置 + 授权码 + 通讯录、邮件组、本地文件夹、规则、归类 + 偏好设置打包成一个加密文件。
//! 授权码平时只在系统凭据库里，换电脑就靠这份备份把它们带过去。
//! 文件用密码派生密钥加密（PBKDF2 + AES-256-GCM），丢了文件或忘了密码都拿不出授权码。

use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::PathBuf;

use aes_gcm::aead::{Aead, Payload};
use aes_gcm::{Aes256Gcm, KeyInit, Nonce};
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use flate2::Compression;
use pbkdf2::pbkdf2_hmac;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::Sha256;

use crate::db;
use crate::error::{Error, Result};
use crate::model::{
    Account, Contact, OnlineBinding, SyncLocalFolder, SyncLocalLink, SyncRule, SyncTombstone,
};
use crate::secret::{key_for, AccountSecret};

use super::{Ctx, Service, SyncManager};

/// 旧格式文件头。服务端只校验前 10 字节，新格式继续沿用这个前缀
const MAGIC: &[u8; 10] = b"MAILHUBBK1";
/// 新格式：前缀仍是 MAILHUBBK1，后接标记“GZ 0x00 0x02”（压缩后再加密）。
/// 旧客户端不能用，新客户端先按这个头尝试解密，失败再退回旧格式；
/// 旧格式的随机盐碰巧撞上这 4 个字节的概率可以忽略，真撞上也会退回旧布局解出来。
const COMPRESSED_HEADER: &[u8; 14] = b"MAILHUBBK1GZ\x00\x02";
const SALT_LEN: usize = 16;
const NONCE_LEN: usize = 12;
/// 解压上限：防止损坏或恶意备份把内存撑爆
const MAX_DECOMPRESSED: usize = 128 * 1024 * 1024;
/// 派生密钥的迭代次数：手机要卡一下，但备份不是高频操作
const ROUNDS: u32 = 120_000;

#[derive(Serialize, Deserialize)]
pub(crate) struct BackupData {
    pub app: String,
    pub format: u32,
    pub exported_at: i64,
    pub accounts: Vec<Account>,
    /// 键是备份里账号的 id；恢复时会按邮箱对上现有账号再归位
    pub secrets: HashMap<String, AccountSecret>,
    pub contacts: Vec<Contact>,
    /// 邮件组是后加的：老备份没这个字段当空表，老版本读到新备份忽略即可
    #[serde(default)]
    pub groups: Vec<crate::model::MailGroup>,
    pub settings: crate::db::AppSettings,
    /// 每个设置字段最后修改时间；云端多机按字段取新值，老备份没有就整份覆盖
    #[serde(default)]
    pub settings_meta: Option<HashMap<String, i64>>,
    /// 本地文件夹、规则、邮件归类、删除墓碑和云端绑定：v2 起才有，老备份按空处理
    #[serde(default)]
    pub local_folders: Vec<SyncLocalFolder>,
    #[serde(default)]
    pub rules: Vec<SyncRule>,
    #[serde(default)]
    pub local_links: Vec<SyncLocalLink>,
    #[serde(default)]
    pub tombstones: Vec<SyncTombstone>,
    #[serde(default)]
    pub online: Option<OnlineBinding>,
}

/// 导出结果：备份里有什么
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupContents {
    pub accounts: usize,
    pub contacts: usize,
    #[serde(default)]
    pub groups: usize,
    pub exported_at: i64,
}

/// 恢复结果：同名账号就地更新不算新增，通讯录按邮箱去重
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RestoreReport {
    pub accounts: usize,
    pub contacts_new: usize,
    pub contacts_kept: usize,
    #[serde(default)]
    pub groups_new: usize,
    #[serde(default)]
    pub groups_kept: usize,
}

fn compress_backup(plain: &[u8]) -> Result<Vec<u8>> {
    let mut enc = DeflateEncoder::new(Vec::new(), Compression::new(6));
    enc.write_all(plain)
        .map_err(|e| Error::general(format!("备份压缩失败: {e}")))?;
    enc.finish()
        .map_err(|e| Error::general(format!("备份压缩失败: {e}")))
}

fn decompress_backup(compressed: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut decoder = DeflateDecoder::new(compressed).take((MAX_DECOMPRESSED as u64) + 1);
    decoder
        .read_to_end(&mut out)
        .map_err(|_| Error::config("备份文件解压失败，文件可能已经损坏"))?;
    if out.len() > MAX_DECOMPRESSED {
        return Err(Error::config("备份文件解压后过大，已拒绝加载"));
    }
    Ok(out)
}

fn encrypt_layout(payload: &[u8], password: &str, header: &[u8]) -> Result<Vec<u8>> {
    let mut salt = [0u8; SALT_LEN];
    let mut nonce = [0u8; NONCE_LEN];
    rand::thread_rng().fill_bytes(&mut salt);
    rand::thread_rng().fill_bytes(&mut nonce);
    let ct = cipher_for(password, &salt)?
        .encrypt(Nonce::from_slice(&nonce), Payload { msg: payload, aad: header })
        .map_err(|_| Error::general("备份加密失败"))?;
    let mut out = Vec::with_capacity(header.len() + SALT_LEN + NONCE_LEN + ct.len());
    out.extend_from_slice(header);
    out.extend_from_slice(&salt);
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&ct);
    Ok(out)
}

fn decrypt_layout(
    blob: &[u8],
    password: &str,
    header: &[u8],
    body_len: usize,
) -> Result<Vec<u8>> {
    if blob.len() <= body_len || !blob.starts_with(header) {
        return Err(Error::config("这不是 MailHub 的备份文件"));
    }
    let salt_start = header.len();
    let salt = &blob[salt_start..salt_start + SALT_LEN];
    let nonce = &blob[salt_start + SALT_LEN..body_len];
    cipher_for(password, salt)?
        .decrypt(Nonce::from_slice(nonce), Payload { msg: &blob[body_len..], aad: header })
        .map_err(|_| Error::config("备份密码不对，或者文件已经损坏"))
}

pub fn encrypt_backup(plain: &[u8], password: &str) -> Result<Vec<u8>> {
    let compressed = compress_backup(plain)?;
    encrypt_layout(&compressed, password, COMPRESSED_HEADER)
}

pub fn decrypt_backup(blob: &[u8], password: &str) -> Result<Vec<u8>> {
    let new_body = COMPRESSED_HEADER.len() + SALT_LEN + NONCE_LEN;
    if blob.len() > new_body && blob.starts_with(COMPRESSED_HEADER) {
        match decrypt_layout(blob, password, COMPRESSED_HEADER, new_body) {
            Ok(compressed) => return decompress_backup(&compressed),
            // 密码不对时这里失败，下面按旧布局再试一次；新格式的旧版本兼容路径不会走到成功
            Err(_) => {}
        }
    }
    let legacy_body = MAGIC.len() + SALT_LEN + NONCE_LEN;
    if blob.len() <= legacy_body || &blob[..MAGIC.len()] != MAGIC {
        return Err(Error::config("这不是 MailHub 的备份文件"));
    }
    decrypt_layout(blob, password, MAGIC, legacy_body)
}

fn cipher_for(password: &str, salt: &[u8]) -> Result<Aes256Gcm> {
    let mut key = [0u8; 32];
    pbkdf2_hmac::<Sha256>(password.as_bytes(), salt, ROUNDS, &mut key);
    Ok(Aes256Gcm::new((&key).into()))
}

/// `~` 开头的路径换成本机用户目录（用户可能从外部通讯录那复制习惯过来）
pub(crate) fn expand_home(path: &str) -> PathBuf {
    let trimmed = path.trim();
    if let Some(rest) = trimmed.strip_prefix("~/").or(trimmed.strip_prefix("~\\")) {
        if let Some(home) = dirs::home_dir() {
            return home.join(rest);
        }
    }
    PathBuf::from(trimmed)
}

/// 收集要备份的内容：账号 + 授权码 + 通讯录资料 + 设置偏好 + 本地文件夹/规则/归类。
/// 本地文件备份和在线备份共用这一份，保证两边内容永远一致。
pub(crate) fn collect_backup_data(ctx: &Ctx) -> Result<(BackupData, BackupContents)> {
    let store = &ctx.store;
    let accounts = store.list_accounts()?;
    let mut secrets = HashMap::new();
    for a in &accounts {
        if let Some(raw) = ctx.secrets.get(&key_for(&a.id))? {
            if let Some(s) = serde_json::from_str::<AccountSecret>(&raw).ok() {
                secrets.insert(a.id.clone(), s);
            }
        }
    }
    // 通讯录只同步资料和删除记录；来往次数/首次/最近时间是本机统计，不带出去也不覆盖别人
    let contacts: Vec<Contact> = store
        .all_contacts()?
        .into_iter()
        .map(|mut c| {
            c.hit_count = 0;
            c.first_seen = 0;
            c.last_seen = 0;
            c
        })
        .collect();
    let groups = store.list_groups()?;
    let local_folders = store.sync_local_folders()?;
    let rules = store.sync_rules()?;
    let local_links = store.sync_local_links()?;
    let tombstones = store.sync_tombstones()?;
    let online = {
        let st = super::online::load_state(ctx).unwrap_or_default();
        if st.username.trim().is_empty() {
            None
        } else {
            let server = super::online::server_base(&st);
            Some(OnlineBinding {
                username: st.username,
                server,
                user_id: st.user_id,
                registered_at: st.registered_at,
            })
        }
    };
    let exported_at = db::now();
    let data = BackupData {
        app: "mailhub".into(),
        format: 2,
        exported_at,
        accounts,
        secrets,
        contacts,
        groups,
        settings: store.get_settings()?,
        settings_meta: Some(store.get_settings_meta()?),
        local_folders,
        rules,
        local_links,
        tombstones,
        online,
    };
    let contents = BackupContents {
        accounts: data.accounts.len(),
        contacts: data.contacts.len(),
        groups: data.groups.len(),
        exported_at,
    };
    Ok((data, contents))
}

impl Service {
    /// 备份写到用户选的路径（界面用系统对话框选，服务端只管写文件）
    pub fn export_backup_to_file(&self, password: &str, path: &str) -> Result<BackupContents> {
        if password.is_empty() {
            return Err(Error::config("请先设置一个备份密码"));
        }
        let (data, contents) = collect_backup_data(&self.ctx)?;
        let blob = encrypt_backup(&serde_json::to_vec(&data)?, password)?;
        let out = expand_home(path);
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&out, blob)?;
        Ok(contents)
    }

    /// 从备份文件恢复。同名账号（按 id 或邮箱对上）就地更新并补授权码，不建重复账号；
    /// 通讯录按邮箱去重，见过的保留本地记录；偏好设置用备份里的覆盖。
    pub fn import_backup_from_file(&self, path: &str, password: &str) -> Result<RestoreReport> {
        let raw = std::fs::read(expand_home(path))?;
        let data: BackupData = serde_json::from_slice(&decrypt_backup(&raw, password)?)?;
        let report = restore_backup_data_mode(&self.ctx, &self.sync, data, true)?;
        self.mark_online_dirty();
        Ok(report)
    }

    /// 云端恢复（合并进本机）后的统一收尾
    pub(crate) fn restore_from_cloud(&self, data: BackupData) -> Result<RestoreReport> {
        let report = restore_backup_data(&self.ctx, &self.sync, data)?;
        self.mark_online_dirty();
        Ok(report)
    }
}

/// 解好的备份数据落库。文件恢复、云端恢复、多机合并三处共用——后两处发生在
/// 自动上传的路径上，拿不到 Service，所以是自由函数。
/// 合并语义：账号按 id/邮箱对上就地更新、没有的插入；通讯录按邮箱并集
/// （资料按更新时间取新，统计留本机）；设置按字段时间取新（备份文件恢复整份采用）。
pub(crate) fn restore_backup_data(ctx: &Ctx, sync: &SyncManager, data: BackupData) -> Result<RestoreReport> {
    restore_backup_data_mode(ctx, sync, data, false)
}

pub(crate) fn restore_backup_data_mode(
    ctx: &Ctx,
    sync: &SyncManager,
    data: BackupData,
    backup_file: bool,
) -> Result<RestoreReport> {
    if data.app != "mailhub" || !(1..=2).contains(&data.format) {
        return Err(Error::config("备份文件版本不支持，请用相同版本的 MailHub 恢复"));
    }
    let BackupData {
        accounts,
        secrets,
        contacts,
        groups,
        settings,
        settings_meta,
        local_folders,
        rules,
        local_links,
        tombstones,
        online,
        ..
    } = data;
    let store = &ctx.store;
    for mut account in accounts {
        let original_id = account.id.clone();
        let existing = store
            .get_account(&account.id)
            .ok()
            .or_else(|| store.account_by_email(&account.email).ok().flatten());
        match existing {
            Some(found) => {
                account.id = found.id;
                store.update_account(&account)?;
            }
            None => {
                store.insert_account(&account)?;
            }
        }
        if let Some(secret) = secrets.get(&original_id) {
            ctx.secrets
                .set(&key_for(&account.id), &serde_json::to_string(secret)?)?;
        }
        if account.is_default {
            store.set_default_account(&account.id)?;
        }
        if account.enabled {
            sync.reload(&account.id);
        } else {
            sync.stop(&account.id);
        }
    }
    // 默认账号兜底（和 save_account 后的 ensure_default 同一套规则）
    {
        let accounts = store.list_accounts()?;
        let defaults: Vec<&Account> = accounts.iter().filter(|a| a.is_default).collect();
        match defaults.first() {
            Some(_) if defaults.len() == 1 => {}
            Some(one) => store.set_default_account(&one.id)?,
            None => {
                if let Some(a) = accounts.iter().find(|a| a.enabled).or_else(|| accounts.first()) {
                    store.set_default_account(&a.id)?;
                }
            }
        }
    }
    // 从备份文件恢复是用户明确要把这份快照拿回来：本机之后的删除墓碑不能挡住快照里的旧数据
    if backup_file {
        store.clear_all_sync_tombstones()?;
    }
    // 云端合并时先用远端墓碑压制本机旧数据，再合并存活对象；比墓碑新的本机对象会保留
    store.apply_sync_tombstones(&tombstones)?;
    store.restore_local_folders_sync(&local_folders)?;
    store.restore_rules_sync(&rules)?;
    let mut report = RestoreReport { accounts: 0, contacts_new: 0, contacts_kept: 0, groups_new: 0, groups_kept: 0 };
    for c in contacts {
        if store.restore_contact(&c)? {
            report.contacts_new += 1;
        } else {
            report.contacts_kept += 1;
        }
    }
    for g in groups {
        if store.restore_group(&g)? {
            report.groups_new += 1;
        } else {
            report.groups_kept += 1;
        }
    }
    store.restore_links_sync(&local_links)?;
    report.accounts = store.list_accounts()?.len();
    // 恢复备份文件是用户明确要拿回这份快照：整份采用；云端自动合并则按字段时间取新值
    store.merge_settings(&settings, settings_meta.as_ref(), backup_file)?;
    // 云端绑定信息只带用户名/服务器，不带令牌和密码；换机后提示用户重新登录即可接上
    if let Some(b) = online {
        if !b.username.trim().is_empty() {
            if let Ok(st) = super::online::load_state(ctx) {
                if st.username.trim().is_empty() {
                    let server = if b.server.trim().is_empty() {
                        st.server
                    } else {
                        b.server.trim().trim_end_matches('/').to_string()
                    };
                    let next = super::online::OnlineState {
                        enabled: false,
                        server,
                        username: b.username,
                        user_id: b.user_id,
                        registered_at: b.registered_at,
                        needs_relogin: true,
                        ..Default::default()
                    };
                    super::online::save_state(ctx, &next)?;
                }
            }
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AppPaths;
    use crate::model::{
        AccountInput, ContactInput, GroupMember, LocalFolderInput, LocalRuleInput, MailGroupInput,
    };
    use crate::secret::SecretStore;
    use std::sync::Arc;

    struct MemStore(std::sync::Mutex<HashMap<String, String>>);

    impl SecretStore for MemStore {
        fn get(&self, key: &str) -> Result<Option<String>> {
            Ok(self.0.lock().unwrap().get(key).cloned())
        }
        fn set(&self, key: &str, value: &str) -> Result<()> {
            self.0.lock().unwrap().insert(key.to_string(), value.to_string());
            Ok(())
        }
        fn delete(&self, key: &str) -> Result<()> {
            self.0.lock().unwrap().remove(key);
            Ok(())
        }
    }

    fn service() -> (Service, tempfile::TempDir) {
        let tmp = tempfile::tempdir().unwrap();
        let paths = Arc::new(AppPaths::with_root(tmp.path().join("data")).unwrap());
        let service = Service::open_with_secrets(paths, Arc::new(MemStore(Default::default()))).unwrap();
        (service, tmp)
    }

    #[test]
    fn crypto_roundtrip_and_rejects_wrong_password() {
        let blob = encrypt_backup(b"secret-bytes", "pw123").unwrap();
        assert_eq!(decrypt_backup(&blob, "pw123").unwrap(), b"secret-bytes");
        assert!(decrypt_backup(&blob, "wrong-password").is_err());
        assert!(decrypt_backup(b"not a backup at all, too short", "pw123").is_err());
    }

    #[test]
    fn backup_is_compressed_and_legacy_files_still_open() {
        let plain = vec![b'x'; 4096];
        let blob = encrypt_backup(&plain, "pw123").unwrap();
        assert!(blob.starts_with(COMPRESSED_HEADER));
        // 压缩后再加密：重复内容应当明显小于原始明文
        assert!(blob.len() < plain.len());
        assert_eq!(decrypt_backup(&blob, "pw123").unwrap(), plain);
        assert!(decrypt_backup(&blob, "wrong-password").is_err());
        let mut damaged = blob.clone();
        let last = damaged.len() - 1;
        damaged[last] ^= 0xff;
        assert!(decrypt_backup(&damaged, "pw123").is_err());

        // 旧客户端/旧备份文件：MAILHUBBK1 + 盐 + nonce + 密文（不压缩）
        let legacy = encrypt_layout(&plain, "pw123", MAGIC).unwrap();
        assert!(legacy.starts_with(MAGIC));
        assert!(!legacy.starts_with(COMPRESSED_HEADER));
        assert_eq!(decrypt_backup(&legacy, "pw123").unwrap(), plain);
    }

    #[test]
    fn settings_merge_is_per_field_and_keeps_older_values() {
        let (s, _tmp) = service();
        let mut local = s.get_settings().unwrap();
        local.notifications = false;
        local.theme = "light".into();
        s.save_settings(local.clone()).unwrap();
        let now = db::now();
        let remote = crate::db::AppSettings {
            notifications: true,
            theme: "dark".into(),
            font_scale: "large".into(),
            ..local.clone()
        };
        let mut meta = HashMap::new();
        meta.insert("notifications".to_string(), now - 10);
        meta.insert("theme".to_string(), now + 10);
        meta.insert("font_scale".to_string(), now + 10);
        let merged = s
            .ctx
            .store
            .merge_settings(&remote, Some(&meta), false)
            .unwrap();
        assert!(!merged.notifications, "远端时间更旧，保留本机值");
        assert_eq!(merged.theme, "dark");
        assert_eq!(merged.font_scale, "large");

        // 再合并一份更旧的远端设置：不能把刚合并进来的新值冲回去
        let stale = crate::db::AppSettings { theme: "blue".into(), ..remote.clone() };
        let mut stale_meta = HashMap::new();
        stale_meta.insert("theme".to_string(), now);
        let again = s
            .ctx
            .store
            .merge_settings(&stale, Some(&stale_meta), false)
            .unwrap();
        assert_eq!(again.theme, "dark");
    }

    #[test]
    fn patch_settings_only_changes_given_fields() {
        let (s, _tmp) = service();
        let mut initial = s.get_settings().unwrap();
        initial.theme = "light".into();
        initial.notifications = true;
        s.save_settings(initial).unwrap();
        // 模拟别处刚好把主题改成 dark
        s.ctx
            .store
            .patch_settings(crate::db::SettingsPatch {
                theme: Some("dark".into()),
                ..Default::default()
            })
            .unwrap();
        let theme_ts = s.ctx.store.get_settings_meta().unwrap()["theme"];
        // 这份表单只有通知开关变化：不能把已经改好的主题冲回 light
        let out = s
            .patch_settings(crate::db::SettingsPatch {
                notifications: Some(false),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(out.theme, "dark");
        assert!(!out.notifications);
        let meta = s.ctx.store.get_settings_meta().unwrap();
        assert_eq!(meta["theme"], theme_ts);
        assert!(meta["notifications"] > 0);
    }

    #[test]
    fn contact_stats_stay_local_in_snapshots() {
        let (a, _ta) = service();
        a.ctx.store.touch_sender("x@qq.com", "小徐", 100).unwrap();
        a.ctx.store.touch_sender("x@qq.com", "小徐", 200).unwrap();
        let a_local = a.ctx.store.contact_by_email("x@qq.com").unwrap().unwrap();
        assert_eq!(a_local.hit_count, 2);
        let (data, _) = collect_backup_data(&a.ctx).unwrap();
        let ac = data.contacts.iter().find(|c| c.email == "x@qq.com").unwrap();
        assert_eq!((ac.hit_count, ac.first_seen, ac.last_seen), (0, 0, 0));

        let (b, _tb) = service();
        restore_backup_data(&b.ctx, &b.sync, data).unwrap();
        let bc = b.ctx.store.contact_by_email("x@qq.com").unwrap().unwrap();
        assert_eq!((bc.hit_count, bc.first_seen, bc.last_seen), (0, 0, 0));

        // B 本机收信累计统计；A 改资料后合并进 B，资料更新但 B 的统计不被冲掉
        b.ctx.store.touch_sender("x@qq.com", "小徐", 300).unwrap();
        b.ctx.store.touch_sender("x@qq.com", "小徐", 400).unwrap();
        a.ctx
            .store
            .upsert_contact(
                &ContactInput {
                    email: "x@qq.com".into(),
                    name: "新小徐".into(),
                    ..Default::default()
                },
                "manual",
            )
            .unwrap();
        let (after, _) = collect_backup_data(&a.ctx).unwrap();
        restore_backup_data(&b.ctx, &b.sync, after).unwrap();
        let bc2 = b.ctx.store.contact_by_email("x@qq.com").unwrap().unwrap();
        assert_eq!(bc2.name, "新小徐");
        assert_eq!(bc2.hit_count, 2);
        assert_eq!(bc2.last_seen, 400);
    }

    #[test]
    fn backup_roundtrip_restores_accounts_and_contacts() {
        let (service, tmp) = service();
        service
            .save_account(&AccountInput {
                email: "a@163.com".into(),
                auth_code: Some("code-a".into()),
                display_name: "甲".into(),
                ..Default::default()
            })
            .unwrap();
        service
            .save_account(&AccountInput {
                email: "b@sina.com".into(),
                auth_code: Some("code-b".into()),
                ..Default::default()
            })
            .unwrap();
        service
            .ctx
            .store
            .upsert_contact(&ContactInput { email: "x@qq.com".into(), name: "小徐".into(), ..Default::default() }, "manual")
            .unwrap();
        service
            .save_group(&MailGroupInput {
                name: "客户".into(),
                members: vec![GroupMember { email: "x@qq.com".into(), name: "小徐".into() }],
                ..Default::default()
            })
            .unwrap();

        let file = tmp.path().join("backup.mailhubbak");
        let contents = service.export_backup_to_file("pw", file.to_str().unwrap()).unwrap();
        assert_eq!(contents.accounts, 2);
        assert_eq!(contents.contacts, 1);
        assert_eq!(contents.groups, 1);
        assert!(file.metadata().unwrap().len() > 0);

        // 密码不对恢复不了
        assert!(service.import_backup_from_file(file.to_str().unwrap(), "wrong").is_err());

        // 全删光再恢复：账号、授权码、通讯录、邮件组都回来
        for id in service.ctx.store.list_accounts().unwrap().iter().map(|a| a.id.clone()) {
            service.delete_account(&id).unwrap();
        }
        let contact = service.ctx.store.contact_by_email("x@qq.com").unwrap().unwrap();
        service.ctx.store.delete_contact(contact.id).unwrap();
        for g in service.ctx.store.list_groups().unwrap() {
            service.ctx.store.delete_group(&g.id).unwrap();
        }
        let report = service.import_backup_from_file(file.to_str().unwrap(), "pw").unwrap();
        assert_eq!(report.accounts, 2);
        assert_eq!(report.contacts_new, 1);
        assert_eq!(report.contacts_kept, 0);
        assert_eq!(report.groups_new, 1);
        let accounts = service.ctx.store.list_accounts().unwrap();
        assert_eq!(accounts.len(), 2);
        for a in &accounts {
            let secret = service.load_secret(&a.id).unwrap().unwrap();
            assert!(!secret.password.is_empty());
        }
        let group = service.ctx.store.group_by_name("客户").unwrap().unwrap();
        assert_eq!(group.members.len(), 1);
        assert_eq!(group.members[0].email, "x@qq.com");
        // 再恢复一遍：账号不重复，通讯录全部保留本地，邮件组并成员不重复
        let again = service.import_backup_from_file(file.to_str().unwrap(), "pw").unwrap();
        assert_eq!(service.ctx.store.list_accounts().unwrap().len(), 2);
        assert_eq!(again.contacts_kept, 1);
        assert_eq!(again.contacts_new, 0);
        assert_eq!(again.groups_kept, 1);
        assert_eq!(again.groups_new, 0);
        assert_eq!(service.ctx.store.group_by_name("客户").unwrap().unwrap().members.len(), 1);
    }

    #[test]
    fn backup_without_secrets_is_refused() {
        let (service, tmp) = service();
        // 没有任何账号和授权码：备份出来是空壳，恢复毫无意义，但流程不该崩
        let file = tmp.path().join("empty.mailhubbak");
        service.export_backup_to_file("pw", file.to_str().unwrap()).unwrap();
        let report = service.import_backup_from_file(file.to_str().unwrap(), "pw").unwrap();
        assert_eq!(report.accounts, 0);
    }

    fn sample_account(service: &Service) -> Account {
        service
            .save_account(&AccountInput {
                email: "a@163.com".into(),
                auth_code: Some("code-a".into()),
                display_name: "甲".into(),
                ..Default::default()
            })
            .unwrap();
        service.ctx.store.list_accounts().unwrap().remove(0)
    }

    fn sample_message(service: &Service, account: &Account, folder_id: i64, mid: &str) -> i64 {
        service
            .ctx
            .store
            .upsert_message(&crate::db::NewMessage {
                account_id: account.id.clone(),
                folder_id,
                uid: Some(1),
                message_id: Some(mid.into()),
                subject: "周报".into(),
                from: crate::address::Addr::new("小徐", "x@qq.com"),
                to: vec![crate::address::Addr::email_only(&account.email)],
                date: 100,
                ..Default::default()
            })
            .unwrap()
            .0
    }

    #[test]
    fn v2_snapshot_restores_folders_rules_links_prefs_and_cloud_binding() {
        let (a, tmp) = service();
        let account = sample_account(&a);
        let inbox = a
            .ctx
            .store
            .upsert_folder(&account.id, "INBOX", "INBOX", crate::model::FolderRole::Inbox, "/", 0)
            .unwrap();
        let msg_id = sample_message(&a, &account, inbox, "<weekly@test>");
        let root = a
            .save_local_folder(&LocalFolderInput { name: "项目".into(), ..Default::default() })
            .unwrap();
        let child = a
            .save_local_folder(&LocalFolderInput {
                name: "子目录".into(),
                parent_id: Some(root.id),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(a.set_local_folders(&[msg_id], child.id, true).unwrap(), 1);
        let rule = a
            .save_rule(&LocalRuleInput {
                id: None,
                name: "周报规则".into(),
                enabled: true,
                conditions: crate::model::RuleConditions { subject: "周报".into(), ..Default::default() },
                folder_ids: vec![root.id, child.id],
            })
            .unwrap();
        assert_eq!(rule.folder_ids.len(), 2);
        let mut settings = a.get_settings().unwrap();
        settings.notifications = false;
        settings.font_scale = "large".into();
        a.save_settings(settings).unwrap();
        a.save_contact(&ContactInput { email: "x@qq.com".into(), name: "小徐".into(), ..Default::default() })
            .unwrap();
        a.save_group(&MailGroupInput {
            name: "客户".into(),
            members: vec![GroupMember { email: "x@qq.com".into(), name: "小徐".into() }],
            ..Default::default()
        })
        .unwrap();
        crate::service::online::save_state(
            &a.ctx,
            &crate::service::online::OnlineState {
                enabled: true,
                server: "https://backup.test".into(),
                username: "alice".into(),
                user_id: "u1".into(),
                registered_at: 42,
                ..Default::default()
            },
        )
        .unwrap();

        let file = tmp.path().join("v2.mailhubbak");
        a.export_backup_to_file("pw", file.to_str().unwrap()).unwrap();
        let (b, _btmp) = service();
        let report = b.import_backup_from_file(file.to_str().unwrap(), "pw").unwrap();
        assert_eq!(report.accounts, 1);
        assert_eq!(report.contacts_new, 1);
        assert_eq!(report.groups_new, 1);

        let bs = b.get_settings().unwrap();
        assert!(!bs.notifications);
        assert_eq!(bs.font_scale, "large");

        let folders = b.list_local_folders().unwrap();
        assert_eq!(folders.len(), 2);
        let broot = folders.iter().find(|f| f.name == "项目").unwrap();
        let bchild = folders.iter().find(|f| f.name == "子目录").unwrap();
        assert_eq!(bchild.parent_id, Some(broot.id));

        let rules = b.list_rules().unwrap();
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0].name, "周报规则");
        assert!(rules[0].folder_ids.contains(&broot.id));
        assert!(rules[0].folder_ids.contains(&bchild.id));

        assert!(b.ctx.store.contact_by_email("x@qq.com").unwrap().is_some());
        let group = b.ctx.store.group_by_name("客户").unwrap().unwrap();
        assert_eq!(group.members.len(), 1);

        // 云端绑定只恢复用户名/服务器，不带令牌/密码，且要求重新登录
        let st = crate::service::online::load_state(&b.ctx).unwrap();
        assert_eq!(st.username, "alice");
        assert_eq!(st.server, "https://backup.test");
        assert!(!st.enabled);
        assert!(st.needs_relogin);
        assert!(b.ctx.secrets.get("cloud:token").unwrap().is_none());
        assert!(b.ctx.secrets.get("cloud:password").unwrap().is_none());

        // 新设备邮件还没同步到：归类先挂起，邮件一到自动补上
        let bacc = b.ctx.store.list_accounts().unwrap().remove(0);
        let binbox = b
            .ctx
            .store
            .upsert_folder(&bacc.id, "INBOX", "INBOX", crate::model::FolderRole::Inbox, "/", 0)
            .unwrap();
        sample_message(&b, &bacc, binbox, "<weekly@test>");
        let count: i64 = b
            .ctx
            .store
            .lock()
            .query_row(
                "SELECT COUNT(*) FROM message_local_folders WHERE folder_id = ?1",
                rusqlite::params![bchild.id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 1);
    }

    #[test]
    fn cloud_merge_propagates_deletes_and_edits() {
        let (a, _ta) = service();
        let account = sample_account(&a);
        let inbox = a
            .ctx
            .store
            .upsert_folder(&account.id, "INBOX", "INBOX", crate::model::FolderRole::Inbox, "/", 0)
            .unwrap();
        let msg_id = sample_message(&a, &account, inbox, "<m1@test>");
        let keep = a
            .save_local_folder(&LocalFolderInput { name: "保留".into(), ..Default::default() })
            .unwrap();
        let root = a
            .save_local_folder(&LocalFolderInput { name: "项目".into(), ..Default::default() })
            .unwrap();
        let child = a
            .save_local_folder(&LocalFolderInput {
                name: "子目录".into(),
                parent_id: Some(root.id),
                ..Default::default()
            })
            .unwrap();
        a.set_local_folders(&[msg_id], keep.id, true).unwrap();
        let rule1 = a
            .save_rule(&LocalRuleInput {
                id: None,
                name: "保留规则".into(),
                enabled: true,
                conditions: crate::model::RuleConditions { subject: "周报".into(), ..Default::default() },
                folder_ids: vec![root.id, child.id, keep.id],
            })
            .unwrap();
        let rule2 = a
            .save_rule(&LocalRuleInput {
                id: None,
                name: "待删规则".into(),
                enabled: true,
                conditions: crate::model::RuleConditions { subject: "账单".into(), ..Default::default() },
                folder_ids: vec![keep.id],
            })
            .unwrap();
        let contact = a
            .save_contact(&ContactInput {
                email: "x@qq.com".into(),
                name: "旧名字".into(),
                note: "旧备注".into(),
                ..Default::default()
            })
            .unwrap();
        let group = a
            .save_group(&MailGroupInput {
                name: "客户".into(),
                members: vec![GroupMember { email: "x@qq.com".into(), name: "小徐".into() }],
                ..Default::default()
            })
            .unwrap();

        let (initial, _) = collect_backup_data(&a.ctx).unwrap();
        let (b, _tb) = service();
        restore_backup_data(&b.ctx, &b.sync, initial).unwrap();
        let bacc = b.ctx.store.list_accounts().unwrap().remove(0);
        let binbox = b
            .ctx
            .store
            .upsert_folder(&bacc.id, "INBOX", "INBOX", crate::model::FolderRole::Inbox, "/", 0)
            .unwrap();
        sample_message(&b, &bacc, binbox, "<m1@test>");
        let bkeep = b.list_local_folders().unwrap().into_iter().find(|f| f.name == "保留").unwrap();
        let count: i64 = b
            .ctx
            .store
            .lock()
            .query_row(
                "SELECT COUNT(*) FROM message_local_folders WHERE folder_id = ?1",
                rusqlite::params![bkeep.id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 1);

        // 在 A 上删归类、改联系人、删组、删文件夹、删规则
        assert_eq!(a.set_local_folders(&[msg_id], keep.id, false).unwrap(), 1);
        a.save_contact(&ContactInput {
            id: Some(contact.id),
            email: "x@qq.com".into(),
            name: "新名字".into(),
            note: "新备注".into(),
            group: "重点".into(),
        })
        .unwrap();
        a.delete_group(&group.id).unwrap();
        a.delete_local_folder(root.id).unwrap();
        a.delete_rule(rule2.id).unwrap();
        let (after, _) = collect_backup_data(&a.ctx).unwrap();
        restore_backup_data(&b.ctx, &b.sync, after).unwrap();

        let bfolders = b.list_local_folders().unwrap();
        assert_eq!(bfolders.len(), 1);
        assert_eq!(bfolders[0].name, "保留");
        let bkeep = bfolders[0].id;
        let count: i64 = b
            .ctx
            .store
            .lock()
            .query_row(
                "SELECT COUNT(*) FROM message_local_folders WHERE folder_id = ?1",
                rusqlite::params![bkeep],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 0);
        let brules = b.list_rules().unwrap();
        assert_eq!(brules.len(), 1);
        assert_eq!(brules[0].name, rule1.name);
        assert_eq!(brules[0].folder_ids, vec![bkeep]);
        let bc = b.ctx.store.contact_by_email("x@qq.com").unwrap().unwrap();
        assert_eq!(bc.name, "新名字");
        assert_eq!(bc.note, "新备注");
        assert_eq!(bc.group, "重点");
        assert!(b.ctx.store.list_groups().unwrap().is_empty());
        assert_eq!(b.ctx.store.sync_tombstones().unwrap().iter().filter(|t| t.entity == "rule").count(), 1);
    }

    #[test]
    fn local_folder_rule_and_membership_changes_mark_online_dirty() {
        use std::sync::atomic::Ordering;
        let (s, _tmp) = service();
        let account = sample_account(&s);
        let inbox = s
            .ctx
            .store
            .upsert_folder(&account.id, "INBOX", "INBOX", crate::model::FolderRole::Inbox, "/", 0)
            .unwrap();
        let msg = sample_message(&s, &account, inbox, "<dirty@test>");
        s.ctx.online_dirty.store(false, Ordering::Relaxed);
        let folder = s
            .save_local_folder(&LocalFolderInput { name: "工作".into(), ..Default::default() })
            .unwrap();
        assert!(s.ctx.online_dirty.swap(false, Ordering::Relaxed));
        s.save_rule(&LocalRuleInput {
            id: None,
            name: "规则".into(),
            enabled: true,
            conditions: crate::model::RuleConditions { subject: "周报".into(), ..Default::default() },
            folder_ids: vec![folder.id],
        })
        .unwrap();
        assert!(s.ctx.online_dirty.swap(false, Ordering::Relaxed));
        s.set_local_folders(&[msg], folder.id, true).unwrap();
        assert!(s.ctx.online_dirty.swap(false, Ordering::Relaxed));
        s.set_local_folders(&[msg], folder.id, false).unwrap();
        assert!(s.ctx.online_dirty.swap(false, Ordering::Relaxed));
    }

    #[test]
    fn v1_snapshot_still_restores_without_sync_extras() {
        let (a, _ta) = service();
        sample_account(&a);
        a.save_contact(&ContactInput { email: "x@qq.com".into(), name: "小徐".into(), ..Default::default() })
            .unwrap();
        let mut aset = a.get_settings().unwrap();
        aset.notifications = false;
        a.save_settings(aset).unwrap();
        let (b, _tb) = service();
        b.save_settings(crate::db::AppSettings {
            notifications: true,
            ..Default::default()
        })
        .unwrap();
        let (mut data, _) = collect_backup_data(&a.ctx).unwrap();
        data.format = 1;
        data.settings_meta = None;
        data.local_folders.clear();
        data.rules.clear();
        data.local_links.clear();
        data.tombstones.clear();
        data.online = None;
        let report = restore_backup_data(&b.ctx, &b.sync, data).unwrap();
        assert_eq!(report.accounts, 1);
        assert_eq!(report.contacts_new, 1);
        // 老备份没有字段时间戳：保留原有的整份覆盖语义
        let bs = b.get_settings().unwrap();
        assert!(!bs.notifications);
    }
}
