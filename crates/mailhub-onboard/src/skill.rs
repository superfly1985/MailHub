//! 接入 Skill：内容内嵌自仓库 `skill/mailhub/`，安装就是把这几份文件复制到对应 Agent 的
//! Skill 目录。Skill 是给 Agent 看的操作说明，不携带任何执行脚本。

use std::fs;
use std::path::{Path, PathBuf};

/// 内嵌内容 = 仓库 skill/mailhub/ 下的文件；发布安装包时随程序一起编译进去
const SKILL_MD: &str = include_str!("../../../skill/mailhub/SKILL.md");
const REF_AGENTS: &str = include_str!("../../../skill/mailhub/references/supported-agents.md");
const REF_TROUBLE: &str = include_str!("../../../skill/mailhub/references/troubleshooting.md");
const REF_SECURITY: &str = include_str!("../../../skill/mailhub/references/security.md");

const FILES: &[(&str, &str)] = &[
    ("SKILL.md", SKILL_MD),
    ("references/supported-agents.md", REF_AGENTS),
    ("references/troubleshooting.md", REF_TROUBLE),
    ("references/security.md", REF_SECURITY),
];

/// ZCode 的用户级 Skill 目录：优先 ~/.zcode/skills，没有但存在 ~/.agents/skills 时用后者
pub fn zcode_skill_dir(home: &Path) -> PathBuf {
    let primary = home.join(".zcode").join("skills");
    if primary.is_dir() || home.join(".zcode").is_dir() {
        return primary.join("mailhub");
    }
    home.join(".agents").join("skills").join("mailhub")
}

pub fn workbuddy_skill_dir(home: &Path) -> PathBuf {
    home.join(".workbuddy").join("skills").join("mailhub")
}

/// 覆盖安装（目录就是本 Skill 的安装位置，重复运行 = 更新内容）
pub fn install(dir: &Path) -> Result<(), String> {
    for (rel, content) in FILES {
        let path = dir.join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("创建 {} 失败: {e}", parent.display()))?;
        }
        fs::write(&path, content).map_err(|e| format!("写入 {} 失败: {e}", path.display()))?;
    }
    Ok(())
}

pub fn is_installed(dir: &Path) -> bool {
    dir.join("SKILL.md").is_file()
}

pub fn remove(dir: &Path) -> Result<(), String> {
    // 只删确认是本 Skill 的目录：没有 SKILL.md 或内容对不上就不动
    let marker = dir.join("SKILL.md");
    if dir.exists() && !marker.is_file() {
        return Err(format!("{} 里没有 SKILL.md，不是本 Skill 的目录，不删除", dir.display()));
    }
    if let Ok(existing) = fs::read_to_string(&marker) {
        if !existing.contains("mailhub-mcp") {
            return Err(format!("{} 的内容不是本 Skill，不删除", dir.display()));
        }
    }
    if !dir.exists() {
        return Ok(());
    }
    fs::remove_dir_all(dir).map_err(|e| format!("删除 {} 失败: {e}", dir.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skill_files_are_complete() {
        assert!(SKILL_MD.contains("mail_account_add"));
        assert!(REF_AGENTS.contains("WorkBuddy"));
        assert!(REF_TROUBLE.contains("mail_sync"));
        assert!(REF_SECURITY.contains("凭据管理器"));
    }
}
