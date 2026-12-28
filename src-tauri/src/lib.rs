//! 桌面壳：启动服务、托盘、窗口、事件转发。业务逻辑都在 mailhub-core。

mod commands;
mod events;
mod protocol;
mod state;
mod tray;

use std::sync::Arc;

use tauri::{AppHandle, Manager, WindowEvent};
use tauri_plugin_dialog::{DialogExt, MessageDialogKind};
use tauri_plugin_window_state::StateFlags;

use mailhub_core::config::AppPaths;
use mailhub_core::service::Service;

use state::AppState;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // 开机自启时带 --silent：不弹窗口，安静地待在托盘里
    let silent = std::env::args().skip(1).any(|a| a == "--silent");

    tauri::Builder::default()
        // 单实例插件必须最先注册：第二次启动时把已有窗口叫到前台。
        // 带 --silent 的（开机自启、MCP 拉起）不打扰用户：主程序本来就在，什么都不用做
        .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            if !args.iter().any(|a| a == "--silent") {
                commands::show_window(app)
            }
        }))
        .plugin(
            tauri_plugin_window_state::Builder::default()
                // 显不显示由我们自己控制（看 --silent），不恢复这个状态
                .with_state_flags(StateFlags::SIZE | StateFlags::POSITION | StateFlags::MAXIMIZED)
                .build(),
        )
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec!["--silent"]),
        ))
        // 自动更新：更新源优先自家服务器，失败落 GitHub Releases（顺序在 tauri.conf.json 的 endpoints）
        .plugin(tauri_plugin_updater::Builder::new().build())
        .register_uri_scheme_protocol(protocol::SCHEME, protocol::handle)
        .invoke_handler(tauri::generate_handler![
            commands::api,
            commands::open_window,
            commands::take_compose_prefill,
            commands::open_attachment,
            commands::preview_attachment,
            commands::show_in_folder,
            commands::pick_attachments,
            commands::describe_files,
            commands::mcp_config,
            commands::quit_app,
            commands::restart_app,
            commands::set_window_theme,
            commands::app_info
        ])
        .setup(move |app| boot(app.handle().clone(), silent))
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                // 写信窗口点 X 只是收起来：内容留在窗口里，草稿照常自动保存，发送后自动收起
                if window.label().starts_with("compose") {
                    api.prevent_close();
                    let _ = window.hide();
                    return;
                }
                // 关主窗口 = 收进托盘，邮件照常收（设置里可以改）
                let minimize = window
                    .app_handle()
                    .try_state::<AppState>()
                    .is_some_and(|s| s.settings().minimize_to_tray);
                if minimize && window.label() == "main" {
                    api.prevent_close();
                    let _ = window.hide();
                }
            }
        })
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

/// 启动核心服务并注册托盘。出错就弹窗说明，用户点确定后退出。
fn boot(app: AppHandle, silent: bool) -> Result<(), Box<dyn std::error::Error>> {
    let started = start_services();
    let state = match started {
        Ok(s) => s,
        Err(e) => {
            tracing::error!(target: "mailhub_app", error = %e, "启动失败");
            let closing = app.clone();
            app.dialog()
                .message(format!("MailHub 启动失败：{e}"))
                .title("MailHub")
                .kind(MessageDialogKind::Error)
                .show(move |_| closing.exit(1));
            return Ok(());
        }
    };

    let autostart = state.settings().autostart;
    app.manage(state);
    tray::create(&app)?;
    commands::apply_autostart(&app, autostart);
    events::spawn(app.clone());

    if let Some(w) = app.get_webview_window("main") {
        // 窗口先按上次的尺寸位置恢复好，再显示出来
        if silent {
            let _ = w.hide();
        } else {
            let _ = w.show();
            let _ = w.set_focus();
        }
    }
    Ok(())
}

fn start_services() -> mailhub_core::Result<AppState> {
    // 用户在设置里确认过的存储目录迁移要赶在打开数据库之前做
    mailhub_core::config::migrate_if_requested()?;
    let paths = Arc::new(AppPaths::new()?);
    paths.init_logging();
    tracing::info!(target: "mailhub_app", version = env!("CARGO_PKG_VERSION"), "MailHub 启动");

    let service = Arc::new(Service::open(paths.clone())?);
    service.start_sync()?;
    let router = mailhub_core::http::router(service.clone());
    // 本地 HTTP 给 MCP 和用户自己的脚本用
    tauri::async_runtime::block_on(mailhub_core::http::start(
        service.clone(),
        paths.clone(),
        AppPaths::DEFAULT_HTTP_PORT,
    ))?;
    Ok(AppState {
        service,
        router,
        paths,
    })
}
