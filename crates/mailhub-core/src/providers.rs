use serde::Serialize;

/// 国内主流邮箱的客户端接入参数。全部走标准协议（IMAP 收 / SMTP 发），
/// 登录用网页端生成的"客户端授权码"，不是登录密码。
#[derive(Debug, Clone, Copy, Serialize)]
pub struct Preset {
    pub id: &'static str,
    pub name: &'static str,
    pub domains: &'static [&'static str],
    pub imap_host: &'static str,
    pub imap_port: u16,
    pub smtp_host: &'static str,
    pub smtp_port: u16,
    /// 授权码获取路径，显示在添加账号的表单里
    pub hint: &'static str,
    /// 网易系必须登录后先发 ID 命令，否则打开信箱回 "Unsafe Login"
    pub always_send_id: bool,
}

const NETEASE_HINT: &str = "网页版：设置 → POP3/SMTP/IMAP → 开启「IMAP/SMTP服务」→ 新增授权密码（16 位，不是登录密码）";

pub static PRESETS: &[Preset] = &[
    Preset {
        id: "163",
        name: "网易 163 邮箱",
        domains: &["163.com"],
        imap_host: "imap.163.com",
        imap_port: 993,
        smtp_host: "smtp.163.com",
        smtp_port: 465,
        hint: NETEASE_HINT,
        always_send_id: true,
    },
    Preset {
        id: "126",
        name: "网易 126 邮箱",
        domains: &["126.com"],
        imap_host: "imap.126.com",
        imap_port: 993,
        smtp_host: "smtp.126.com",
        smtp_port: 465,
        hint: NETEASE_HINT,
        always_send_id: true,
    },
    Preset {
        id: "yeah",
        name: "网易 yeah.net",
        domains: &["yeah.net"],
        imap_host: "imap.yeah.net",
        imap_port: 993,
        smtp_host: "smtp.yeah.net",
        smtp_port: 465,
        hint: NETEASE_HINT,
        always_send_id: true,
    },
    Preset {
        id: "qq",
        name: "QQ 邮箱",
        domains: &["qq.com"],
        imap_host: "imap.qq.com",
        imap_port: 993,
        smtp_host: "smtp.qq.com",
        smtp_port: 465,
        hint: "网页版：设置 → 账号与安全 → 「POP3/IMAP/SMTP/Exchange 服务」→ 开启 IMAP/SMTP 服务 → 生成授权码（16 位）",
        always_send_id: false,
    },
    Preset {
        id: "foxmail",
        name: "Foxmail",
        domains: &["foxmail.com"],
        imap_host: "imap.qq.com",
        imap_port: 993,
        // Foxmail 账号就是 QQ 邮箱账号，smtp.foxmail.com 这个域名并不存在
        smtp_host: "smtp.qq.com",
        smtp_port: 465,
        hint: "在 QQ 邮箱网页版登录 Foxmail 账号：设置 → 账号与安全 → 开启 IMAP/SMTP 服务 → 生成授权码（16 位）",
        always_send_id: false,
    },
    Preset {
        id: "sina",
        name: "新浪邮箱",
        domains: &["sina.com"],
        imap_host: "imap.sina.com",
        imap_port: 993,
        smtp_host: "smtp.sina.com",
        smtp_port: 465,
        hint: "网页版：设置 → 邮件收发 → 客户端授权码 → 开启并生成。新浪服务器只支持较老的加密方式，MailHub 已默认兼容",
        always_send_id: false,
    },
    Preset {
        id: "sina_cn",
        name: "新浪 sina.cn",
        domains: &["sina.cn"],
        imap_host: "imap.sina.cn",
        imap_port: 993,
        smtp_host: "smtp.sina.cn",
        smtp_port: 465,
        hint: "网页版：设置 → 客户端授权码 → 开启并生成",
        always_send_id: false,
    },
    Preset {
        id: "139",
        name: "中国移动 139 邮箱",
        domains: &["139.com"],
        imap_host: "imap.139.com",
        imap_port: 993,
        smtp_host: "smtp.139.com",
        smtp_port: 465,
        hint: "网页版：设置 → 邮箱设置 → 客户端设置 → 生成授权码",
        always_send_id: false,
    },
    Preset {
        id: "189",
        name: "中国电信 189 邮箱",
        domains: &["189.cn"],
        imap_host: "imap.189.cn",
        imap_port: 993,
        smtp_host: "smtp.189.cn",
        smtp_port: 465,
        hint: "网页版：设置 → 邮箱设置 → 客户端授权码 → 生成",
        always_send_id: false,
    },
    Preset {
        id: "aliyun",
        name: "阿里云邮箱",
        domains: &["aliyun.com"],
        imap_host: "imap.aliyun.com",
        imap_port: 993,
        smtp_host: "smtp.aliyun.com",
        smtp_port: 465,
        hint: "网页版：设置 → 邮箱安全 → 客户端授权码 → 生成",
        always_send_id: false,
    },
    Preset {
        id: "gmail",
        name: "Gmail",
        domains: &["gmail.com"],
        imap_host: "imap.gmail.com",
        imap_port: 993,
        smtp_host: "smtp.gmail.com",
        smtp_port: 465,
        hint: "需开启两步验证后在 Google 账号里生成「应用专用密码」",
        always_send_id: false,
    },
];

pub static CUSTOM: Preset = Preset {
    id: "custom",
    name: "自定义（IMAP/SMTP）",
    domains: &[],
    imap_host: "",
    imap_port: 993,
    smtp_host: "",
    smtp_port: 465,
    hint: "填写服务商或公司 IT 给出的 IMAP / SMTP 服务器地址",
    always_send_id: false,
};

pub fn all() -> Vec<Preset> {
    let mut v: Vec<Preset> = PRESETS.to_vec();
    v.push(CUSTOM);
    v
}

pub fn find(id: &str) -> Option<&'static Preset> {
    PRESETS.iter().find(|p| p.id == id)
}

/// 按邮箱域名匹配预设。
pub fn detect(email: &str) -> Option<&'static Preset> {
    let domain = email.rsplit('@').next()?.trim().to_ascii_lowercase();
    if domain.is_empty() {
        return None;
    }
    PRESETS.iter().find(|p| p.domains.iter().any(|d| *d == domain))
}

pub fn must_send_id(preset: &str) -> bool {
    find(preset).map(|p| p.always_send_id).unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_by_domain() {
        assert_eq!(detect("someone@163.com").unwrap().id, "163");
        assert_eq!(detect("SOMEONE@QQ.COM").unwrap().id, "qq");
        assert_eq!(detect("a@foxmail.com").unwrap().smtp_host, "smtp.qq.com");
        assert_eq!(detect("a@yeah.net").unwrap().smtp_host, "smtp.yeah.net");
        assert!(detect("a@example.corp").is_none());
    }

    #[test]
    fn only_netease_requires_id() {
        assert!(must_send_id("163"));
        assert!(!must_send_id("qq"));
    }
}
