//! 本地虚拟文件夹与本地收信规则。全部只读写本地数据库，不碰 IMAP/SMTP。

use crate::error::Result;
use crate::model::*;

use super::Service;

impl Service {
    pub fn list_local_folders(&self) -> Result<Vec<LocalFolder>> {
        self.ctx().store.list_local_folders()
    }

    pub fn save_local_folder(&self, input: &LocalFolderInput) -> Result<LocalFolder> {
        self.ctx().store.save_local_folder(input)
    }

    pub fn delete_local_folder(&self, id: i64) -> Result<()> {
        self.ctx().store.delete_local_folder(id)
    }

    pub fn list_rules(&self) -> Result<Vec<LocalRule>> {
        self.ctx().store.list_rules()
    }

    pub fn save_rule(&self, input: &LocalRuleInput) -> Result<LocalRule> {
        self.ctx().store.save_rule(input)
    }

    pub fn delete_rule(&self, id: i64) -> Result<()> {
        self.ctx().store.delete_rule(id)
    }

    pub fn apply_rules(&self, rule_id: Option<i64>, preview: bool) -> Result<RuleApplyReport> {
        self.ctx().store.apply_rules(rule_id, preview)
    }

    pub fn set_local_folders(&self, ids: &[i64], folder_id: i64, add: bool) -> Result<usize> {
        self.ctx().store.set_local_folders(ids, folder_id, add)
    }
}
