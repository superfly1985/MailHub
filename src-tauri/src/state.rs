//! 进程内共享的状态：业务全在 mailhub-core 的 Service 里，壳只管窗口、托盘和转发。

use std::sync::Arc;

use mailhub_core::config::AppPaths;
use mailhub_core::service::Service;

pub struct AppState {
    pub service: Arc<Service>,
    /// 和本地 HTTP、MCP 共用的同一套路由，界面在进程内直接调
    pub router: mailhub_core::http::ApiRouter,
    pub paths: Arc<AppPaths>,
}

impl AppState {
    /// 收件箱里没读的邮件总数，给托盘提示和任务栏角标用
    pub fn unread(&self) -> i64 {
        self.service
            .list_accounts()
            .map(|v| v.iter().map(|a| a.unread).sum())
            .unwrap_or(0)
    }

    pub fn settings(&self) -> mailhub_core::db::AppSettings {
        self.service.get_settings().unwrap_or_default()
    }
}
