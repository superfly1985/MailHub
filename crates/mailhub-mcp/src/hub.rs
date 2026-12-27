//! 和 MailHub 主程序之间的连接：读 `runtime.json` 拿端口和令牌，走本机回环地址调本地 HTTP 接口。
//! 主程序没在运行时把它拉起来（`--silent`：不弹窗口，安静地待在托盘里）。

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use mailhub_core::config::AppPaths;
use mailhub_core::http;
use mailhub_core::service::RuntimeInfo;
use reqwest::{Method, StatusCode};
use rmcp::{ErrorData, model::ErrorCode};
use serde_json::Value;

/// 普通请求：查列表、读邮件、改标记
const CALL_TIMEOUT: Duration = Duration::from_secs(120);
/// 读一封还没下载正文的邮件：主程序要去服务器取
const READ_TIMEOUT: Duration = Duration::from_secs(200);
/// 发送、全量同步、导入导出
const SLOW_TIMEOUT: Duration = Duration::from_secs(600);
/// 拉起主程序后最多等这么久。开机后第一次冷启动要过杀毒扫描和库恢复，
/// 30 秒在慢机器上不够（实测出现过刚好卡在 30 秒报错、下一次调用就正常的情况）
const START_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Clone)]
pub struct Hub {
    client: reqwest::Client,
    paths: Arc<AppPaths>,
    /// 端口 + 令牌；主程序重启后会变，变了就置空重连
    info: Arc<Mutex<Option<RuntimeInfo>>>,
}

/// 请求失败的两种情况：主程序联系不上（可以重连再试），或者接口明确报错
enum Failure {
    Gone(String),
    Api(ErrorData),
}

impl From<Failure> for ErrorData {
    fn from(f: Failure) -> Self {
        match f {
            Failure::Gone(msg) => gone(&msg),
            Failure::Api(e) => e,
        }
    }
}

impl Hub {
    pub fn new(paths: Arc<AppPaths>) -> Result<Self, ErrorData> {
        let client = reqwest::Client::builder()
            // 只连 127.0.0.1，不能被系统代理或 HTTP_PROXY 环境变量带偏
            .no_proxy()
            .connect_timeout(Duration::from_secs(2))
            .build()
            .map_err(|e| internal("创建本地 HTTP 客户端失败", e))?;
        Ok(Self {
            client,
            paths,
            info: Arc::new(Mutex::new(None)),
        })
    }

    /// 保证已经连上主程序；没在运行就拉起来并等它就绪
    async fn ensure(&self) -> Result<(), ErrorData> {
        if self.snapshot().is_some() {
            return Ok(());
        }
        if let Some(info) = self.probe().await {
            *self.info.lock().unwrap_or_else(|e| e.into_inner()) = Some(info);
            return Ok(());
        }
        launch_main_app()?;
        let deadline = Instant::now() + START_TIMEOUT;
        loop {
            tokio::time::sleep(Duration::from_millis(400)).await;
            if let Some(info) = self.probe().await {
                *self.info.lock().unwrap_or_else(|e| e.into_inner()) = Some(info);
                return Ok(());
            }
            if Instant::now() > deadline {
                return Err(ErrorData::internal_error(
                    "MailHub 主程序没有及时启动。请先手动打开 MailHub，再重试",
                    None,
                ));
            }
        }
    }

    fn snapshot(&self) -> Option<RuntimeInfo> {
        self.info.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// 读 runtime.json 并用 /api/health 验证令牌还有效
    async fn probe(&self) -> Option<RuntimeInfo> {
        let info = http::read_runtime(&self.paths).ok()?;
        let url = format!("http://127.0.0.1:{}/api/health", info.port);
        let resp = self.client.get(url).bearer_auth(&info.token).send().await.ok()?;
        resp.status().is_success().then_some(info)
    }

    pub async fn get(&self, path: &str) -> Result<Value, ErrorData> {
        self.request(Method::GET, path, None, CALL_TIMEOUT).await
    }

    pub async fn delete(&self, path: &str) -> Result<Value, ErrorData> {
        self.request(Method::DELETE, path, None, CALL_TIMEOUT).await
    }

    pub async fn post(&self, path: &str, body: Option<&Value>) -> Result<Value, ErrorData> {
        self.request(Method::POST, path, body, CALL_TIMEOUT).await
    }

    pub async fn post_slow(&self, path: &str, body: Option<&Value>) -> Result<Value, ErrorData> {
        self.request(Method::POST, path, body, SLOW_TIMEOUT).await
    }

    pub async fn get_read(&self, path: &str) -> Result<Value, ErrorData> {
        self.request(Method::GET, path, None, READ_TIMEOUT).await
    }

    async fn request(&self, method: Method, path: &str, body: Option<&Value>, timeout: Duration) -> Result<Value, ErrorData> {
        self.ensure().await?;
        match self.once(method.clone(), path, body, timeout).await {
            Err(Failure::Gone(msg)) => {
                // 主程序中途重启过，端口和令牌都换了：重连一次再试。
                // 刚重启的实例可能还没把新的 runtime.json 写完整，第一次重连可能
                // 还是撞上旧文件，所以连试两轮，每轮都重新拉起并等就绪
                let mut last = msg;
                for _ in 0..2 {
                    *self.info.lock().unwrap_or_else(|e| e.into_inner()) = None;
                    if let Ok(()) = self.ensure().await {
                        match self.once(method.clone(), path, body, timeout).await {
                            Ok(value) => return Ok(value),
                            Err(Failure::Gone(m)) => last = m,
                            Err(e @ Failure::Api(_)) => return Err(e.into()),
                        }
                    }
                }
                Err(gone(&last))
            }
            other => Ok(other?),
        }
    }

    async fn once(&self, method: Method, path: &str, body: Option<&Value>, timeout: Duration) -> Result<Value, Failure> {
        let Some(info) = self.snapshot() else {
            return Err(Failure::Gone("还没有连上 MailHub 主程序".into()));
        };
        let mut req = self
            .client
            .request(method, format!("http://127.0.0.1:{}/api{path}", info.port))
            .bearer_auth(&info.token)
            .timeout(timeout);
        if let Some(b) = body {
            req = req.json(b);
        }
        let resp = req.send().await.map_err(|_| Failure::Gone("连不上 MailHub 主程序".into()))?;
        let status = resp.status();
        if status == StatusCode::UNAUTHORIZED {
            // 令牌对不上 = runtime.json 已经是别的实例写的
            return Err(Failure::Gone("MailHub 主程序已重启".into()));
        }
        let bytes = resp
            .bytes()
            .await
            .map_err(|_| Failure::Gone("读取 MailHub 的返回时连接断了".into()))?;
        if status.is_success() {
            return serde_json::from_slice(&bytes).map_err(|e| Failure::Api(internal("MailHub 返回的内容读不懂", e)));
        }
        // 出错时接口回 `{"kind", "message"}`；参数没解析过的时候只回一行纯文本，照样当错误信息带给 agent
        let value = serde_json::from_slice::<Value>(&bytes)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).trim().to_string()));
        Err(Failure::Api(api_error(&value, status)))
    }
}

fn gone(msg: &str) -> ErrorData {
    ErrorData::internal_error(
        format!("{msg}。请等几秒重试一次；若托盘里有 MailHub 图标但仍然报错，打开 MailHub 主窗口看看状态"),
        None,
    )
}

/// 接口返回的错误体是 `{"kind", "message"}`，也可能是一行纯文本；参数问题算调用方错误，其余带上传给 agent
fn api_error(value: &Value, status: StatusCode) -> ErrorData {
    let message = match value {
        Value::String(text) if !text.is_empty() => text.chars().take(400).collect(),
        Value::String(_) => format!("MailHub 接口返回 {}", status.as_u16()),
        _ => value
            .get("message")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| format!("MailHub 接口返回 {}", status.as_u16())),
    };
    let kind = value.get("kind").and_then(Value::as_str).unwrap_or("general").to_string();
    let data = serde_json::json!({ "kind": kind });
    match kind.as_str() {
        "config" | "not_found" => ErrorData::new(ErrorCode::INVALID_PARAMS, message, Some(data)),
        _ => ErrorData::new(ErrorCode::INTERNAL_ERROR, message, Some(data)),
    }
}

fn internal(what: &str, e: impl std::fmt::Display) -> ErrorData {
    ErrorData::internal_error(format!("{what}: {e}"), None)
}

/// 把查询参数拼到路径后面；值做百分号编码
pub fn with_query(path: &str, pairs: &[(&str, String)]) -> String {
    if pairs.is_empty() {
        return path.to_string();
    }
    let query: Vec<String> = pairs.iter().map(|(k, v)| format!("{}={}", k, encode(v))).collect();
    format!("{path}?{}", query.join("&"))
}

/// 查询串里的值：只保留无需编码的字符，中文和空格都编掉
pub fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(*b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// 找 MailHub 主程序：环境变量指定 → 和本程序同目录 → 上一级（安装后本程序在 bin/ 里）
fn find_main_exe() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("MAILHUB_EXE").filter(|p| !p.is_empty()) {
        let p = PathBuf::from(p);
        return p.is_file().then_some(p);
    }
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?.to_path_buf();
    ["MailHub.exe", "mailhub.exe"]
        .iter()
        .map(|name| dir.join(name))
        .find(|p| p.is_file())
        .or_else(|| dir.parent().map(|up| up.join("MailHub.exe")).filter(|p| p.is_file()))
}

fn launch_main_app() -> Result<(), ErrorData> {
    let exe = find_main_exe().ok_or_else(|| {
        ErrorData::internal_error("MailHub 主程序没有在运行，也没找到 MailHub.exe。请先打开 MailHub", None)
    })?;
    spawn_silent(&exe).map_err(|e| internal(&format!("启动 {} 失败", exe.display()), e))
}

#[cfg(not(windows))]
fn spawn_silent(exe: &std::path::Path) -> std::io::Result<()> {
    std::process::Command::new(exe)
        .arg("--silent")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(|_| ())
}

/// 不用 `std::process::Command`：它在 Windows 上会把本进程所有可继承的句柄传给子进程，
/// agent 接到 MCP 的 stdin/stdout 管道就被主程序一直攥着，MCP 退出后 agent 读不到结束，跟着卡住
#[cfg(windows)]
fn spawn_silent(exe: &std::path::Path) -> std::io::Result<()> {
    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_ACCESS_DENIED};
    use windows_sys::Win32::System::Threading::{
        CreateProcessW, CREATE_BREAKAWAY_FROM_JOB, CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW, PROCESS_INFORMATION,
        STARTUPINFOW,
    };

    fn create(exe: &std::path::Path, flags: u32) -> std::io::Result<()> {
        let mut line = command_line(exe);
        let mut si: STARTUPINFOW = unsafe { std::mem::zeroed() };
        si.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
        let mut pi: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
        let ok = unsafe {
            CreateProcessW(
                std::ptr::null(),
                line.as_mut_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                0,
                flags,
                std::ptr::null(),
                std::ptr::null(),
                &si,
                &mut pi,
            )
        };
        if ok == 0 {
            return Err(std::io::Error::last_os_error());
        }
        unsafe {
            CloseHandle(pi.hThread);
            CloseHandle(pi.hProcess);
        }
        Ok(())
    }

    // 尽量从 agent 的作业（job）里脱身：agent 收摊时不会把留在托盘里的 MailHub 一起带走。系统不让就照常启动
    let base = CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW;
    match create(exe, base | CREATE_BREAKAWAY_FROM_JOB) {
        Err(e) if e.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32) => create(exe, base),
        other => other,
    }
}

/// `"MailHub.exe" --silent`，以 0 结尾的 UTF-16；CreateProcessW 要求命令行放在可写缓冲里
#[cfg(windows)]
fn command_line(exe: &std::path::Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    std::iter::once('"' as u16)
        .chain(exe.as_os_str().encode_wide())
        .chain(["\" --silent", "\0"].into_iter().flat_map(str::encode_utf16))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_values_are_encoded() {
        let p = with_query("/messages", &[("q", "from:张三 发票".to_string()), ("limit", "20".to_string())]);
        assert_eq!(p, "/messages?q=from%3A%E5%BC%A0%E4%B8%89%20%E5%8F%91%E7%A5%A8&limit=20");
        assert_eq!(with_query("/contacts", &[]), "/contacts");
    }

    #[test]
    fn api_errors_keep_their_kind() {
        let e = api_error(&serde_json::json!({ "kind": "config", "message": "缺少参数 to" }), StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(e.code, ErrorCode::INVALID_PARAMS);
        let e = api_error(&serde_json::json!({ "kind": "auth", "message": "授权码错误" }), StatusCode::BAD_GATEWAY);
        assert_eq!(e.code, ErrorCode::INTERNAL_ERROR);
    }

    #[cfg(windows)]
    #[test]
    fn command_line_quotes_a_path_with_spaces() {
        let line = command_line(std::path::Path::new(r"C:\Program Files\MailHub\MailHub.exe"));
        let text: String = line.iter().map(|u| char::from_u32(u32::from(*u)).unwrap()).collect();
        assert_eq!(text, "\"C:\\Program Files\\MailHub\\MailHub.exe\" --silent\0");
    }

    #[test]
    fn plain_text_errors_are_passed_through() {
        let e = api_error(&Value::String("Failed to parse the request body as JSON: group: invalid type".into()), StatusCode::BAD_REQUEST);
        assert_eq!(e.code, ErrorCode::INTERNAL_ERROR);
        assert!(e.message.to_string().starts_with("Failed to parse"));
        let e = api_error(&Value::String(String::new()), StatusCode::BAD_REQUEST);
        assert_eq!(e.message, "MailHub 接口返回 400");
    }
}
