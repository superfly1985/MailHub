//! 把核心库的事件转发给界面；新邮件顺带发系统通知、刷新托盘提示。

use tauri::{AppHandle, Emitter, Manager, Runtime};
use tauri_plugin_notification::NotificationExt;

use mailhub_core::model::{Event, MessageSummary};

use crate::{state::AppState, tray};

pub fn spawn<R: Runtime>(app: AppHandle<R>) {
    let service = app.state::<AppState>().service.clone();
    let mut rx = service.subscribe();
    tauri::async_runtime::spawn(async move {
        loop {
            match rx.recv().await {
                Ok(ev) => handle(&app, ev),
                // 界面反应慢时丢掉几条通知没关系，列表本来就是整表刷新
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(_) => break,
            }
        }
    });
}

fn handle<R: Runtime>(app: &AppHandle<R>, ev: Event) {
    if let Event::NewMessages { messages, .. } = &ev {
        notify(app, messages);
    }
    let lists_changed = matches!(
        ev,
        Event::FoldersChanged { .. } | Event::MessagesChanged { .. } | Event::NewMessages { .. }
    );
    let _ = app.emit("mailhub-event", &ev);
    if lists_changed {
        tray::refresh(app);
    }
}

/// 用户没盯着窗口时才弹系统通知；正看着的话界面内的提示就够了
fn notify<R: Runtime>(app: &AppHandle<R>, messages: &[MessageSummary]) {
    let state = app.state::<AppState>();
    if messages.is_empty() || !state.settings().notifications {
        return;
    }
    let watching = app
        .get_webview_window("main")
        .is_some_and(|w| w.is_visible().unwrap_or(false) && w.is_focused().unwrap_or(false));
    if watching {
        return;
    }
    let (title, body) = if messages.len() == 1 {
        let m = &messages[0];
        let who = if m.from_name.trim().is_empty() { &m.from_email } else { &m.from_name };
        (who.clone(), m.subject.clone())
    } else {
        let names: Vec<&str> = messages.iter().map(|m| m.subject.as_str()).take(3).collect();
        (format!("{} 封新邮件", messages.len()), names.join(" / "))
    };
    let _ = app.notification().builder().title(title).body(body).show();
}
