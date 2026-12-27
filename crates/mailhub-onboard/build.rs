//! bin 目录下的 exe 也要有版本信息：右键属性能看到版本号，卸载登记和排障都靠它。
//! 描述刻意用 ASCII——rc 编译链对中文编码不友好（和 PowerShell 5.1 同一个坑）。

fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let version = std::env::var("CARGO_PKG_VERSION").unwrap_or_default();
        let mut res = winresource::WindowsResource::new();
        res.set("FileDescription", "MailHub onboarding tool");
        res.set("ProductName", "MailHub");
        res.set("OriginalFilename", "mailhub-onboard.exe");
        res.set("FileVersion", &version);
        res.set("ProductVersion", &version);
        res.compile().expect("embed version resource");
    }
}
