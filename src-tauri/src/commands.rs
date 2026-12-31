//! 界面 → 后端的入口。数据类请求统一走 `api`：和本地 HTTP、MCP 用同一套处理器，
//! 界面、脚本、agent 看到的行为完全一致。只有系统相关的操作（打开附件、退出）单独写命令。

use serde::Serialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Mutex;
use tauri::{AppHandle, Manager, Runtime, State};
use tauri_plugin_autostart::ManagerExt;

use mailhub_core::http;
use mailhub_core::model::DraftAttachment;

use crate::state::AppState;

/// 命令出错时回给界面的内容，和接口的错误体一致
#[derive(Debug, Clone, Serialize)]
pub struct ApiFailure {
    pub kind: String,
    pub message: String,
}

impl ApiFailure {
    fn new(kind: &str, message: impl Into<String>) -> Self {
        Self {
            kind: kind.into(),
            message: message.into(),
        }
    }

    fn from_error(e: mailhub_core::Error) -> Self {
        let v = serde_json::to_value(&e).unwrap_or(Value::Null);
        Self::new(v["kind"].as_str().unwrap_or("general"), v["message"].as_str().unwrap_or("操作失败"))
    }
}

/// `path` 是 `/api/` 之后的路径，可以带查询串，比如 `messages?account_id=a1&folder_id=3`
#[tauri::command]
pub async fn api(
    app: AppHandle,
    state: State<'_, AppState>,
    method: String,
    path: String,
    body: Option<Value>,
) -> Result<Value, ApiFailure> {
    let url = format!("/api/{path}");
    let (status, value) = http::call_local(&state.router, &method, &url, body).await;
    if !status.is_success() {
        return Err(ApiFailure::new(
            value["kind"].as_str().unwrap_or("general"),
            value["message"].as_str().unwrap_or("请求失败"),
        ));
    }
    // 开机自启是系统层的事，设置保存成功后顺手应用
    if (method.eq_ignore_ascii_case("post") || method.eq_ignore_ascii_case("patch")) && path == "settings" {
        apply_autostart(&app, state.settings().autostart);
    }
    Ok(value)
}

/// 把"开机自启"的设置同步到系统
pub fn apply_autostart(app: &AppHandle, enable: bool) {
    let manager = app.autolaunch();
    let r = if enable { manager.enable() } else { manager.disable() };
    if let Err(e) = r {
        tracing::warn!(target: "mailhub_app", error = %e, "设置开机自启失败");
    }
}

/// 用系统默认程序打开附件：先落盘到 MailHub 的附件目录，再交给系统
#[tauri::command]
pub async fn open_attachment(state: State<'_, AppState>, id: i64) -> Result<String, ApiFailure> {
    let service = state.service.clone();
    let saved = tauri::async_runtime::spawn_blocking(move || service.save_attachment(id, None))
        .await
        .map_err(|e| ApiFailure::new("general", e.to_string()))?
        .map_err(ApiFailure::from_error)?;
    tauri_plugin_opener::open_path(saved.as_str(), None::<&str>)
        .map_err(|e| ApiFailure::new("general", format!("无法打开附件: {e}")))?;
    Ok(saved)
}

/// 界面内预览附件时回给前端的内容
#[derive(Debug, Clone, Serialize)]
pub struct AttachmentPreview {
    /// "image" | "text"
    pub kind: String,
    pub filename: String,
    pub mime: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bytes_base64: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

const IMAGE_MAX_BYTES: usize = 10 * 1024 * 1024;
const TEXT_MAX_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PreviewKind {
    Image,
    Text,
}

fn normalize_mime(content_type: &str) -> String {
    content_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase()
}

fn file_extension(filename: &str) -> String {
    let name = filename.rsplit(['/', '\\']).next().unwrap_or(filename);
    name.rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .unwrap_or_default()
}

fn image_mime_for_extension(ext: &str) -> Option<&'static str> {
    match ext {
        "png" => Some("image/png"),
        "jpeg" | "jpg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        "bmp" => Some("image/bmp"),
        _ => None,
    }
}

fn text_mime_for_extension(ext: &str) -> Option<&'static str> {
    match ext {
        "txt" | "md" | "csv" | "log" | "ini" | "conf" | "toml" | "yaml" | "yml" => Some("text/plain"),
        "json" => Some("application/json"),
        "xml" => Some("application/xml"),
        _ => None,
    }
}

/// 返回可预览的种类和规范化 MIME；不支持的返回 None
fn classify_preview(filename: &str, content_type: &str) -> Option<(PreviewKind, String)> {
    let mime = normalize_mime(content_type);
    let ext = file_extension(filename);

    // SVG/HTML 可以带脚本，明确排除，哪怕声明的类型看起来像图片或纯文本
    if matches!(mime.as_str(), "image/svg+xml" | "text/html" | "application/xhtml+xml")
        || matches!(ext.as_str(), "svg" | "html" | "htm" | "xhtml")
    {
        return None;
    }

    let image_mime = match mime.as_str() {
        "image/png" | "image/jpeg" | "image/gif" | "image/webp" | "image/bmp" => Some(mime.as_str()),
        _ => None,
    };
    if let Some(m) = image_mime {
        return Some((PreviewKind::Image, m.to_string()));
    }

    let mime_missing = mime.is_empty() || mime == "application/octet-stream";
    if mime_missing {
        if let Some(m) = image_mime_for_extension(&ext) {
            return Some((PreviewKind::Image, m.to_string()));
        }
    }

    if mime == "text/plain" {
        return Some((PreviewKind::Text, "text/plain".to_string()));
    }
    if let Some(m) = text_mime_for_extension(&ext) {
        return Some((PreviewKind::Text, m.to_string()));
    }
    None
}

fn build_preview(filename: String, content_type: String, data: Vec<u8>) -> Result<AttachmentPreview, ApiFailure> {
    use base64::Engine;

    let unsupported = || ApiFailure::new("config", "该附件类型不支持预览，请用系统默认程序打开");
    let (kind, mime) = classify_preview(&filename, &content_type).ok_or_else(unsupported)?;
    match kind {
        PreviewKind::Image => {
            if data.len() > IMAGE_MAX_BYTES {
                return Err(ApiFailure::new("general", "图片超过 10 MB，无法预览，请用系统默认程序打开"));
            }
            Ok(AttachmentPreview {
                kind: "image".to_string(),
                filename,
                mime,
                bytes_base64: Some(base64::engine::general_purpose::STANDARD.encode(&data)),
                text: None,
            })
        }
        PreviewKind::Text => {
            if data.len() > TEXT_MAX_BYTES {
                return Err(ApiFailure::new("general", "文本超过 2 MB，无法预览，请用系统默认程序打开"));
            }
            Ok(AttachmentPreview {
                kind: "text".to_string(),
                filename,
                mime,
                bytes_base64: None,
                text: Some(String::from_utf8_lossy(&data).into_owned()),
            })
        }
    }
}

/// 界面内预览附件：只支持常见位图图片和纯文本，其余交回系统默认程序
#[tauri::command]
pub async fn preview_attachment(state: State<'_, AppState>, id: i64) -> Result<AttachmentPreview, ApiFailure> {
    let service = state.service.clone();
    let (data, filename, content_type) = tauri::async_runtime::spawn_blocking(move || service.attachment_data(id))
        .await
        .map_err(|e| ApiFailure::new("general", e.to_string()))?
        .map_err(ApiFailure::from_error)?;
    build_preview(filename, content_type, data)
}

/// 在资源管理器里定位这个文件
#[tauri::command]
pub fn show_in_folder(path: String) -> Result<(), ApiFailure> {
    tauri_plugin_opener::reveal_item_in_dir(&path).map_err(|e| ApiFailure::new("general", e.to_string()))
}

/// 写信时选附件：弹系统的文件对话框，只记路径。发信时后端直接读文件，不经过界面。
#[tauri::command]
pub async fn pick_attachments(app: AppHandle) -> Result<Vec<DraftAttachment>, ApiFailure> {
    use tauri_plugin_dialog::DialogExt;

    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog()
        .file()
        .add_filter("所有文件", &["*"])
        .pick_files(move |files| {
            let _ = tx.send(files.unwrap_or_default());
        });
    let picked = rx
        .await
        .map_err(|e| ApiFailure::new("general", format!("文件对话框异常: {e}")))?;
    Ok(file_infos(picked.into_iter().filter_map(|f| f.into_path().ok()).collect()))
}

/// 拖进来的文件：补上文件名和大小
#[tauri::command]
pub fn describe_files(paths: Vec<String>) -> Vec<DraftAttachment> {
    file_infos(paths.into_iter().map(std::path::PathBuf::from).collect())
}

fn file_infos(paths: Vec<std::path::PathBuf>) -> Vec<DraftAttachment> {
    paths
        .into_iter()
        .filter_map(|p| {
            let name = p.file_name()?.to_string_lossy().into_owned();
            let size = std::fs::metadata(&p).map(|m| m.len() as i64).unwrap_or(0);
            Some(DraftAttachment {
                path: mailhub_core::config::display_path(&p),
                name,
                size,
            })
        })
        .collect()
}

/// 给 MCP 客户端的配置片段：指向随 MailHub 一起安装的 mailhub-mcp 程序
#[tauri::command]
pub fn mcp_config(app: AppHandle, state: State<'_, AppState>) -> Result<Value, ApiFailure> {
    use tauri::path::BaseDirectory;

    let mut cfg = state
        .service
        .mcp_setup("mailhub-mcp", vec![])
        .map_err(ApiFailure::from_error)?;
    // 安装版在资源目录的 bin/ 下；开发时和主程序在同一个 target 目录
    let exe_dir = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_path_buf()));
    let candidates = [
        exe_dir.map(|d| d.join("mailhub-mcp.exe")),
        app.path().resolve("bin/mailhub-mcp.exe", BaseDirectory::Resource).ok(),
    ];
    if let Some(path) = candidates.into_iter().flatten().find(|p| p.is_file()) {
        cfg["mcpServers"]["mailhub"]["command"] = Value::String(mailhub_core::config::display_path(&path));
    }
    Ok(cfg)
}

/// 退出程序（托盘里的"退出"也走这里）
#[tauri::command]
pub fn quit_app(app: AppHandle) {
    app.exit(0);
}

/// 改完存储位置、界面确认后重启生效
#[tauri::command]
pub fn restart_app(app: AppHandle) {
    app.restart();
}

/// 标题栏等原生部件跟着应用主题走，CSS 类管不到它们
#[tauri::command]
pub fn set_window_theme(window: tauri::WebviewWindow, theme: String) -> Result<(), String> {
    let t = match theme.as_str() {
        "dark" => Some(tauri::Theme::Dark),
        "light" => Some(tauri::Theme::Light),
        _ => None,
    };
    window.set_theme(t).map_err(|e| e.to_string())
}

/// 打开独立窗口：写信、阅读。窗口自己的角色由窗口标签决定（compose-* / reader-*）。
/// 已存在就拿到前台，不重复开。
#[tauri::command]
pub async fn open_window(
    app: AppHandle,
    kind: String,
    arg: Option<String>,
    prefill: Option<Value>,
) -> Result<(), ApiFailure> {
    use tauri::{WebviewUrl, WebviewWindowBuilder};

    let arg = arg.unwrap_or_default();
    // arg：写信 = 这次写信的序号（一次写信一个窗口，互不打扰）；阅读 = 邮件 id
    let (label, title, query, w, h) = match kind.as_str() {
        "compose" => (format!("compose-{arg}"), "写信", format!("index.html?w=compose&arg={arg}"), 980.0, 700.0),
        "reader" => (format!("reader-{arg}"), "邮件阅读", format!("index.html?w=reader&arg={arg}"), 940.0, 680.0),
        _ => return Err(ApiFailure::new("config", format!("未知窗口类型 {kind}"))),
    };
    // 开窗前把写信内容存进内存表，写信窗口按自己的标签来取。
    // 不走 URL 或 localStorage：跨窗口传大块 JSON，这两条路都不可靠。
    if kind == "compose" {
        compose_prefills()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(label.clone(), prefill.unwrap_or_default());
    }
    if let Some(win) = app.get_webview_window(&label) {
        let _ = win.unminimize();
        let _ = win.show();
        let _ = win.set_focus();
        return Ok(());
    }
    WebviewWindowBuilder::new(&app, &label, WebviewUrl::App(query.into()))
        .title(title)
        .inner_size(w, h)
        .min_inner_size(620.0, 460.0)
        .build()
        .map_err(|e| ApiFailure::new("general", format!("打开窗口失败: {e}")))?;
    Ok(())
}

static COMPOSE_PREFILLS: std::sync::OnceLock<Mutex<HashMap<String, Value>>> = std::sync::OnceLock::new();

fn compose_prefills() -> &'static Mutex<HashMap<String, Value>> {
    COMPOSE_PREFILLS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 写信窗口启动时取自己那份写信内容（按窗口标签）。
/// 包一层 { prefill: ... }：空白新邮件的内容本来就是空对象，不能用"空"判断"没拿到"。
#[tauri::command]
pub fn take_compose_prefill(window: tauri::WebviewWindow) -> Value {
    let stored = compose_prefills()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(window.label())
        .cloned();
    json!({ "prefill": stored })
}

#[derive(Serialize)]
pub struct AppInfo {
    pub version: String,
    pub data_dir: String,
    pub log_dir: String,
    /// 本地服务端口（MCP 那页展示用）。令牌不交给界面，界面用不到
    pub port: Option<u16>,
}

#[tauri::command]
pub fn app_info(state: State<'_, AppState>) -> AppInfo {
    let paths = &state.paths;
    AppInfo {
        version: env!("CARGO_PKG_VERSION").into(),
        data_dir: mailhub_core::config::display_path(&paths.root),
        log_dir: mailhub_core::config::display_path(&paths.log_dir),
        port: state.service.runtime().map(|r| r.port),
    }
}

/// 把主窗口拿到前台
pub fn show_window<R: Runtime>(app: &AppHandle<R>) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_raster_images_by_mime_and_extension() {
        assert_eq!(
            classify_preview("a.PNG", "IMAGE/PNG; name=x.png"),
            Some((PreviewKind::Image, "image/png".to_string()))
        );
        assert_eq!(
            classify_preview("photo.JPG", "application/octet-stream"),
            Some((PreviewKind::Image, "image/jpeg".to_string()))
        );
        assert_eq!(
            classify_preview("pic.webp", ""),
            Some((PreviewKind::Image, "image/webp".to_string()))
        );
        assert_eq!(
            classify_preview("pic.bmp", "application/octet-stream"),
            Some((PreviewKind::Image, "image/bmp".to_string()))
        );
        // 有明确的其它 MIME 时不按扩展名当图片
        assert_eq!(classify_preview("fake.png", "application/pdf"), None);
    }

    #[test]
    fn excludes_svg_and_html() {
        assert_eq!(classify_preview("x.svg", "image/svg+xml"), None);
        assert_eq!(classify_preview("x.svg", "application/octet-stream"), None);
        assert_eq!(classify_preview("x.html", "text/html"), None);
        assert_eq!(classify_preview("x.htm", "text/plain"), None);
        assert_eq!(classify_preview("x.xhtml", ""), None);
    }

    #[test]
    fn classifies_text_by_mime_and_extension() {
        assert_eq!(
            classify_preview("notes.dat", "Text/Plain; charset=UTF-8"),
            Some((PreviewKind::Text, "text/plain".to_string()))
        );
        assert_eq!(
            classify_preview("data.JSON", "application/octet-stream"),
            Some((PreviewKind::Text, "application/json".to_string()))
        );
        for ext in ["txt", "md", "csv", "log", "xml", "yaml", "yml", "ini", "conf", "toml"] {
            assert_eq!(
                classify_preview(&format!("file.{ext}"), "").map(|(k, _)| k),
                Some(PreviewKind::Text),
                "extension {ext} should preview as text"
            );
        }
        assert_eq!(classify_preview("doc.pdf", "application/pdf"), None);
        assert_eq!(classify_preview("bin.exe", "application/octet-stream"), None);
    }

    #[test]
    fn builds_image_preview_as_base64() {
        use base64::Engine;
        let preview = build_preview("a.png".into(), "image/png".into(), vec![1, 2, 3]).unwrap();
        assert_eq!(preview.kind, "image");
        assert_eq!(preview.mime, "image/png");
        assert_eq!(preview.filename, "a.png");
        assert_eq!(
            preview.bytes_base64.as_deref(),
            Some(base64::engine::general_purpose::STANDARD.encode([1, 2, 3]).as_str())
        );
        assert!(preview.text.is_none());

        let v = serde_json::to_value(&preview).unwrap();
        assert!(v.get("bytes_base64").is_some());
        assert!(v.get("text").is_none());
    }

    #[test]
    fn builds_text_preview_lossy_and_omits_bytes() {
        let raw = vec![b'o', b'k', 0xff, b'\n'];
        let preview = build_preview("a.txt".into(), "text/plain; charset=utf-8".into(), raw).unwrap();
        assert_eq!(preview.kind, "text");
        assert_eq!(preview.mime, "text/plain");
        assert_eq!(preview.text.as_deref(), Some("ok\u{fffd}\n"));
        assert!(preview.bytes_base64.is_none());

        let v = serde_json::to_value(&preview).unwrap();
        assert!(v.get("text").is_some());
        assert!(v.get("bytes_base64").is_none());
    }

    #[test]
    fn rejects_unsupported_types_with_default_program_hint() {
        let err = build_preview("doc.pdf".into(), "application/pdf".into(), vec![0]).unwrap_err();
        assert_eq!(err.kind, "config");
        assert!(err.message.contains("默认程序"));
    }

    #[test]
    fn enforces_size_caps() {
        let img = build_preview("a.png".into(), "image/png".into(), vec![0; IMAGE_MAX_BYTES + 1]).unwrap_err();
        assert_eq!(img.kind, "general");
        assert!(img.message.contains("默认程序"));

        let txt = build_preview("a.txt".into(), "text/plain".into(), vec![b'a'; TEXT_MAX_BYTES + 1]).unwrap_err();
        assert_eq!(txt.kind, "general");
        assert!(txt.message.contains("默认程序"));

        // 恰好卡在上限允许预览
        assert!(build_preview("a.txt".into(), "text/plain".into(), vec![b'a'; TEXT_MAX_BYTES]).is_ok());
    }
}
