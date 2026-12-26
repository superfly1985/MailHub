//! 托盘：左键单击显示窗口，右键出菜单。有未读时任务栏图标上加个红点。

use tauri::{
    menu::{Menu, MenuItem, PredefinedMenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Manager, Runtime,
};

use crate::{commands, state::AppState};

const SHOW: &str = "show";
const SYNC: &str = "sync";
const QUIT: &str = "quit";

pub fn create(app: &AppHandle) -> tauri::Result<()> {
    let show = MenuItem::with_id(app, SHOW, "显示 MailHub", true, None::<&str>)?;
    let sync = MenuItem::with_id(app, SYNC, "立即同步", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, QUIT, "退出", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&show, &sync, &PredefinedMenuItem::separator(app)?, &quit])?;
    let mut builder = TrayIconBuilder::with_id("main")
        .tooltip("MailHub")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|tray, event| match event.id.as_ref() {
            SHOW => commands::show_window(tray.app_handle()),
            SYNC => sync_now(tray.app_handle()),
            QUIT => tray.app_handle().exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                commands::show_window(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon().cloned() {
        builder = builder.icon(icon);
    }
    builder.build(app)?;
    refresh(app);
    Ok(())
}

/// 托盘菜单上的"立即同步"
fn sync_now<R: Runtime>(app: &AppHandle<R>) {
    let service = app.state::<AppState>().service.clone();
    tauri::async_runtime::spawn(async move {
        for r in service.sync_now(None).await {
            if !r.ok {
                tracing::warn!(target: "mailhub_app", account = %r.account_id, error = ?r.error, "手动同步失败");
            }
        }
    });
}

/// 未读数变了：更新托盘提示和任务栏角标
pub fn refresh<R: Runtime>(app: &AppHandle<R>) {
    let unread = app.state::<AppState>().unread();
    if let Some(t) = app.tray_by_id("main") {
        let _ = t.set_tooltip(Some(if unread > 0 {
            format!("MailHub · {unread} 封未读")
        } else {
            "MailHub".to_string()
        }));
    }
    if let Some(w) = app.get_webview_window("main") {
        let overlay = (unread > 0).then(|| tauri::image::Image::new_owned(dot(), 16, 16));
        let _ = w.set_overlay_icon(overlay);
    }
}

/// 16×16 的红点，盖在任务栏图标右下角
fn dot() -> Vec<u8> {
    let mut rgba = Vec::with_capacity(16 * 16 * 4);
    for y in 0..16 {
        for x in 0..16 {
            let dx = x as f32 + 0.5 - 8.0;
            let dy = y as f32 + 0.5 - 8.0;
            let d = (dx * dx + dy * dy).sqrt();
            // 边缘留一点过渡，缩小显示时不至于毛糙
            let a = ((7.0 - d) / 1.5).clamp(0.0, 1.0);
            rgba.extend_from_slice(&[229, 72, 62, (a * 255.0) as u8]);
        }
    }
    rgba
}
