//! 邮件组（群发用的收件人集合）。读写都很薄，合并语义在 db/groups.rs 和备份里。

use crate::error::Result;
use crate::model::{MailGroup, MailGroupInput};

use super::Service;

impl Service {
    pub fn list_groups(&self) -> Result<Vec<MailGroup>> {
        self.ctx().store.list_groups()
    }

    pub fn save_group(&self, input: &MailGroupInput) -> Result<MailGroup> {
        let group = self.ctx().store.save_group(input)?;
        self.mark_online_dirty();
        Ok(group)
    }

    pub fn delete_group(&self, id: &str) -> Result<()> {
        self.ctx().store.delete_group(id)?;
        self.mark_online_dirty();
        Ok(())
    }
}
