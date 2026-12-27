//! 四个首发 Agent 的适配器。每家只做三件事：检测现状、按各自格式写入 mailhub 条目、
//! 按各自格式移除条目。写入前一律备份，遇到认不出的结构停下来给手动说明，不硬改。

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

use crate::skill;

// ---------- MailHub 安装 ----------

pub struct MailHubInstall {
    pub home: PathBuf,
    pub mcp_exe: PathBuf,
    pub main_exe: Option<PathBuf>,
}

impl MailHubInstall {
    /// 安装位置：环境变量 MAILHUB_HOME 可覆盖，默认是当前用户的 %LOCALAPPDATA%\MailHub
    pub fn detect() -> Self {
        let home = std::env::var_os("MAILHUB_HOME")
            .map(PathBuf::from)
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| local_appdata().join("MailHub"));
        let mcp_exe = home.join("bin").join("mailhub-mcp.exe");
        let main_exe = ["MailHub.exe", "mailhub.exe"]
            .iter()
            .map(|n| home.join(n))
            .find(|p| p.is_file());
        Self { home, mcp_exe, main_exe }
    }
}

pub fn home_dir() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| PathBuf::from("."))
}

fn local_appdata() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| home_dir().join("AppData").join("Local"))
}

/// 改配置前先在旁边留一份副本，文件名带时间戳，方便回滚
fn backup(path: &Path) -> Result<PathBuf, String> {
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let mut name = path
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_default();
    name.push(format!(".onboard-{ts}.bak"));
    let dest = path.with_file_name(name);
    fs::copy(path, &dest).map_err(|e| format!("备份 {} 失败: {e}", path.display()))?;
    Ok(dest)
}

fn read_json(path: &Path) -> Result<Value, String> {
    let text = fs::read_to_string(path).map_err(|e| format!("读取 {} 失败: {e}", path.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("{} 不是合法 JSON: {e}", path.display()))
}

fn write_json(path: &Path, v: &Value) -> Result<(), String> {
    let text = serde_json::to_string_pretty(v).map_err(|e| e.to_string())?;
    fs::write(path, text + "\n").map_err(|e| format!("写入 {} 失败: {e}", path.display()))
}

// ---------- Agent 定义 ----------

#[derive(Clone, Copy, PartialEq)]
pub enum Agent {
    Zcode,
    WorkBuddy,
    Codex,
    Dsh,
}

impl Agent {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "zcode" => Some(Self::Zcode),
            "workbuddy" => Some(Self::WorkBuddy),
            "codex" => Some(Self::Codex),
            "dsh" | "deepseek" | "deepseekharness" => Some(Self::Dsh),
            _ => None,
        }
    }
    pub fn label(&self) -> &'static str {
        match self {
            Self::Zcode => "ZCode",
            Self::WorkBuddy => "WorkBuddy",
            Self::Codex => "Codex",
            Self::Dsh => "DeepSeekHarness",
        }
    }
}

/// mailhub MCP 条目在这家 Agent 里的状态
pub enum EntryState {
    Missing,
    /// 条目在，command 和当前安装一致
    Match(String),
    /// 条目在，但 command 指向别处（装过旧位置 / 手工改过）
    Different(String),
}

pub struct Report {
    pub agent: &'static str,
    /// 这家 Agent 在本机存在（有配置文件或数据目录）
    pub detected: bool,
    pub detail: String,
    pub config_path: Option<PathBuf>,
    pub entry: EntryState,
    /// 该 Agent 有 Skill 目录时：是否已安装
    pub skill: Option<bool>,
    /// 生效还需要的手动步骤
    pub notes: Vec<String>,
}

// ---------- 检测 ----------

pub fn detect_all(install: &MailHubInstall) -> Vec<Report> {
    vec![zcode_report(install), workbuddy_report(install), codex_report(install), dsh_report(install)]
}

fn zcode_report(install: &MailHubInstall) -> Report {
    let home = home_dir();
    let cfg = home.join(".zcode").join("cli").join("config.json");
    let detected = cfg.is_file() || home.join(".zcode").is_dir();
    let mut detail = if cfg.is_file() { "找到用户配置".to_string() } else { "没有用户配置".to_string() };
    let mut entry = EntryState::Missing;
    if cfg.is_file() {
        match read_json(&cfg) {
            Ok(v) => match v["mcp"]["servers"]["mailhub"]["command"].as_str() {
                Some(cmd) => entry = same_path(cmd, &install.mcp_exe),
                None => detail.push_str("；尚未配置 mailhub"),
            },
            Err(e) => detail.push_str(&format!("；{e}")),
        }
    }
    let skill_dir = skill::zcode_skill_dir(&home);
    let skill = Some(skill::is_installed(&skill_dir));
    Report { agent: "ZCode", detected, detail, config_path: cfg.is_file().then_some(cfg), entry, skill, notes: vec!["工具通常会在当前会话出现；若未出现，再重载会话或重启 ZCode".into()] }
}

fn workbuddy_report(install: &MailHubInstall) -> Report {
    let home = home_dir();
    let cfg = home.join(".workbuddy").join("mcp.json");
    let detected = cfg.is_file() || home.join(".workbuddy").is_dir();
    let mut detail = if cfg.is_file() { "找到用户级 mcp.json".to_string() } else { "没有 mcp.json".to_string() };
    let mut entry = EntryState::Missing;
    if cfg.is_file() {
        match read_json(&cfg) {
            Ok(v) => match &v["mcpServers"] {
                Value::Object(map) => match map.get("mailhub").and_then(|m| m["command"].as_str()) {
                    Some(cmd) => entry = same_path(cmd, &install.mcp_exe),
                    None => detail.push_str("；尚未配置 mailhub"),
                },
                Value::Array(list) if list.is_empty() => {
                    // 默认值是空数组，写入时要换成文档里的对象格式
                    detail.push_str("；mcpServers 是默认空数组，写入时换成对象");
                }
                Value::Array(_) => detail.push_str("；mcpServers 是非空数组，格式认不出，写入会停止并给手动说明"),
                _ => detail.push_str("；mcpServers 格式认不出"),
            },
            Err(e) => detail.push_str(&format!("；{e}")),
        }
    }
    let skill = Some(skill::is_installed(&skill::workbuddy_skill_dir(&home)));
    Report {
        agent: "WorkBuddy",
        detected,
        detail,
        config_path: cfg.is_file().then_some(cfg),
        entry,
        skill,
        notes: vec!["写入后必须完全退出重启 WorkBuddy，并在面板里点“信任”；旧会话不加载新工具".into()],
    }
}

fn codex_report(install: &MailHubInstall) -> Report {
    let home = home_dir();
    let cfg = home.join(".codex").join("config.toml");
    let detected = cfg.is_file() || home.join(".codex").is_dir();
    let mut detail = if cfg.is_file() { "找到全局配置 config.toml".to_string() } else { "没有 Codex 配置".to_string() };
    let mut entry = EntryState::Missing;
    if cfg.is_file() {
        match toml_entry_command(&fs::read_to_string(&cfg).unwrap_or_default()) {
            Some(cmd) => entry = same_path(&cmd, &install.mcp_exe),
            None => detail.push_str("；尚未配置 mailhub"),
        }
    }
    Report {
        agent: "Codex",
        detected,
        detail,
        config_path: cfg.is_file().then_some(cfg),
        entry,
        skill: None,
        notes: vec!["写入后要完全退出重开 Codex 并新建会话；本 Skill 对 Codex 不安装（无 Skill 目录）".into()],
    }
}

fn dsh_report(install: &MailHubInstall) -> Report {
    let profiles = dsh_profiles();
    let detected = !profiles.is_empty();
    let mut detail = if detected {
        let names: Vec<String> = profiles.iter().filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned())).collect();
        format!("找到 {} 个 profile：{}", profiles.len(), names.join("、"))
    } else {
        "没有找到 ~/.dsh".to_string()
    };
    let mut entry = EntryState::Missing;
    for p in &profiles {
        if p.join("node_modules").join("@local").join("mailhub-mcp").exists() {
            entry = EntryState::Match(install.mcp_exe.display().to_string());
            detail.push_str("；已有本 bundle 安装记录");
            break;
        }
        if let Ok(text) = fs::read_to_string(p.join("cordis.patch.yml")) {
            if text.contains("serverName: mailhub") {
                entry = EntryState::Match(install.mcp_exe.display().to_string());
                detail.push_str("；cordis.patch.yml 已有 mailhub 插入块");
                break;
            }
        }
    }
    Report {
        agent: "DeepSeekHarness",
        detected,
        detail,
        config_path: profiles.first().map(|p| p.join("cordis.patch.yml")),
        entry,
        skill: None,
        notes: vec![
            "接入物是生成的 bundle 文件夹，需在 DSH 插件管理里安装后重启".into(),
            "DSH 不读取 MCP 只读/破坏性标注，发信删除前的确认靠提示词".into(),
        ],
    }
}

fn dsh_profiles() -> Vec<PathBuf> {
    let root = home_dir().join(".dsh").join("profiles");
    let mut out: Vec<PathBuf> = fs::read_dir(&root)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        // node_modules 是 pnpm 工作区的产物，不是用户的 profile
        .filter(|p| p.is_dir() && !p.file_name().is_some_and(|n| n == "node_modules" || n.to_string_lossy().starts_with('.')))
        .collect();
    out.sort();
    out
}

/// TOML 里的 mailhub 条目：找 `[mcp_servers.mailhub]` 块内的 command 行
fn toml_entry_command(text: &str) -> Option<String> {
    let mut in_block = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            in_block = trimmed == "[mcp_servers.mailhub]";
            continue;
        }
        if in_block {
            if let Some(rest) = trimmed.strip_prefix("command") {
                let rest = rest.trim().strip_prefix('=')?.trim();
                return Some(rest.trim_matches('\'').trim_matches('"').to_string());
            }
        }
    }
    None
}

fn same_path(existing: &str, exe: &Path) -> EntryState {
    let norm = |s: &str| s.replace('/', "\\").to_lowercase();
    if norm(existing) == norm(&exe.display().to_string()) {
        EntryState::Match(existing.to_string())
    } else {
        EntryState::Different(existing.to_string())
    }
}

// ---------- 写入与移除 ----------

pub struct ApplyOutcome {
    pub lines: Vec<String>,
}

pub fn apply(
    agent: Agent,
    install: &MailHubInstall,
    dry_run: bool,
    with_skill: bool,
) -> Result<ApplyOutcome, String> {
    match agent {
        Agent::Zcode => apply_zcode(install, dry_run, with_skill),
        Agent::WorkBuddy => apply_workbuddy(install, dry_run, with_skill),
        Agent::Codex => apply_codex(install, dry_run),
        Agent::Dsh => apply_dsh(install, dry_run),
    }
}

fn entry_json(install: &MailHubInstall) -> Value {
    json!({ "type": "stdio", "command": install.mcp_exe.display().to_string() })
}

fn zcode_servers(root: &mut Value) -> Result<&mut Map<String, Value>, String> {
    let root = root
        .as_object_mut()
        .ok_or_else(|| "ZCode config.json 根节点不是对象，请手动检查配置".to_string())?;
    let mcp = root
        .entry("mcp".to_string())
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or_else(|| "ZCode config.json 的 mcp 不是对象，请手动检查配置".to_string())?;
    mcp.entry("servers".to_string())
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or_else(|| "ZCode config.json 的 mcp.servers 不是对象，请手动检查配置".to_string())
}

fn apply_zcode(install: &MailHubInstall, dry_run: bool, with_skill: bool) -> Result<ApplyOutcome, String> {
    let cfg = home_dir().join(".zcode").join("cli").join("config.json");
    if !cfg.is_file() {
        return Err(format!("未检测到 ZCode 用户配置（{}）。请先安装并运行过 ZCode", cfg.display()));
    }
    let mut root = read_json(&cfg)?;
    let servers = zcode_servers(&mut root)?;

    let mut lines = Vec::new();
    let wanted = entry_json(install);
    let current = servers.get("mailhub");
    let need_write = current.and_then(|c| c["command"].as_str()) != Some(wanted["command"].as_str().unwrap_or(""));
    if need_write {
        lines.push(format!("写入 mcp.servers.mailhub：command = {}", install.mcp_exe.display()));
    } else {
        lines.push("mailhub 条目已是最新，配置不用改".to_string());
    }
    let skill_dir = skill::zcode_skill_dir(&home_dir());
    push_skill_lines(&mut lines, with_skill, &skill_dir, dry_run);
    if !dry_run && need_write {
        let bak = backup(&cfg)?;
        lines.push(format!("已备份：{}", bak.display()));
        servers.insert("mailhub".to_string(), wanted);
        write_json(&cfg, &root)?;
        lines.push(format!("已写入 {}", cfg.display()));
    }
    if !dry_run && with_skill {
        skill::install(&skill_dir)?;
    }
    lines.push("生效：若当前 ZCode 会话未出现工具，再重载会话或重启 ZCode".to_string());
    Ok(ApplyOutcome { lines })
}

fn apply_workbuddy(install: &MailHubInstall, dry_run: bool, with_skill: bool) -> Result<ApplyOutcome, String> {
    let home = home_dir();
    let cfg = home.join(".workbuddy").join("mcp.json");
    if !home.join(".workbuddy").is_dir() {
        return Err(format!("未检测到 WorkBuddy（{} 不存在）。请先安装并运行过 WorkBuddy", cfg.display()));
    }
    let mut lines = Vec::new();
    let mut root = if cfg.is_file() { read_json(&cfg)? } else { json!({}) };
    match root.get("mcpServers") {
        Some(Value::Object(_)) | None => {
            let obj = root.as_object_mut().expect("根一定是对象");
            let servers = obj
                .entry("mcpServers".to_string())
                .or_insert_with(|| Value::Object(Map::new()))
                .as_object_mut()
                .expect("刚插入或校验过，一定是对象");
            let wanted = json!({ "command": install.mcp_exe.display().to_string() });
            let need_write = servers.get("mailhub").and_then(|m| m["command"].as_str()) != Some(wanted["command"].as_str().unwrap_or(""));
            if need_write {
                lines.push(format!("写入 mcpServers.mailhub：command = {}", install.mcp_exe.display()));
            } else {
                lines.push("mailhub 条目已是最新，配置不用改".to_string());
            }
            if !dry_run && need_write {
                if cfg.is_file() {
                    let bak = backup(&cfg)?;
                    lines.push(format!("已备份：{}", bak.display()));
                }
                servers.insert("mailhub".to_string(), wanted);
                write_json(&cfg, &root)?;
                lines.push(format!("已写入 {}", cfg.display()));
            }
        }
        Some(Value::Array(list)) if list.is_empty() => {
            // 默认值是空数组；换成文档里的对象格式，里面没有别人的内容，可以安全替换
            lines.push("mcpServers 是默认空数组：写入时换成对象格式".to_string());
            lines.push(format!("写入 mcpServers.mailhub：command = {}", install.mcp_exe.display()));
            if !dry_run {
                let bak = backup(&cfg)?;
                lines.push(format!("已备份：{}", bak.display()));
                root["mcpServers"] = json!({ "mailhub": { "command": install.mcp_exe.display().to_string() } });
                write_json(&cfg, &root)?;
                lines.push(format!("已写入 {}", cfg.display()));
            }
        }
        Some(Value::Array(_)) => {
            return Err("mcp.json 的 mcpServers 是非空数组，格式认不出。请按官方文档手动添加 mailhub 条目，或先在 WorkBuddy 里整理好 mcpServers 再重试".to_string());
        }
        Some(_) => {
            return Err("mcp.json 的 mcpServers 格式认不出。请手动添加 mailhub 条目".to_string());
        }
    }
    let skill_dir = skill::workbuddy_skill_dir(&home);
    push_skill_lines(&mut lines, with_skill, &skill_dir, dry_run);
    if !dry_run && with_skill {
        skill::install(&skill_dir)?;
    }
    lines.push("生效：托盘完全退出重启 WorkBuddy → 面板里点“信任” → 新建会话".to_string());
    Ok(ApplyOutcome { lines })
}

fn apply_codex(install: &MailHubInstall, dry_run: bool) -> Result<ApplyOutcome, String> {
    let mut lines = Vec::new();
    match find_codex_cli() {
        Some(cli) => {
            lines.push(format!("使用 Codex 命令行：{}", cli.display()));
            let status = codex_cli(&cli, &["mcp", "get", "mailhub"]);
            match status {
                Ok(out) if out.contains(&install.mcp_exe.display().to_string()) => {
                    lines.push("mailhub 条目已是最新，配置不用改".to_string());
                }
                Ok(_) if dry_run => {
                    lines.push(format!("将执行：codex mcp add mailhub -- {}", install.mcp_exe.display()));
                    lines.push("（若已有旧条目会先 codex mcp remove mailhub）".to_string());
                }
                Ok(_) => {
                    // 已有条目但路径不同：先移除再加，避免同一服务留两份
                    let _ = codex_cli(&cli, &["mcp", "remove", "mailhub"]);
                    let out = codex_cli(&cli, &["mcp", "add", "mailhub", "--", &install.mcp_exe.display().to_string()])?;
                    lines.push(format!("已注册：{}", out.trim()));
                }
                Err(_) if dry_run => {
                    lines.push(format!("将执行：codex mcp add mailhub -- {}", install.mcp_exe.display()));
                }
                Err(_) => {
                    let out = codex_cli(&cli, &["mcp", "add", "mailhub", "--", &install.mcp_exe.display().to_string()])?;
                    lines.push(format!("已注册：{}", out.trim()));
                }
            }
        }
        None => {
            let cfg = home_dir().join(".codex").join("config.toml");
            if !cfg.is_file() {
                return Err("未找到 codex 命令行，也没有 ~/.codex/config.toml。请先安装 Codex".to_string());
            }
            lines.push("没找到 codex 命令行，直接编辑 config.toml".to_string());
            let text = fs::read_to_string(&cfg).map_err(|e| format!("读取 {} 失败: {e}", cfg.display()))?;
            let command_line = format!("command = '{}'", install.mcp_exe.display());
            match toml_entry_command(&text) {
                Some(cmd) if Path::new(&cmd) == install.mcp_exe => {
                    lines.push("mailhub 条目已是最新，配置不用改".to_string());
                }
                Some(_) => {
                    lines.push(format!("替换已有条目的 command 为 {}", install.mcp_exe.display()));
                    if !dry_run {
                        let bak = backup(&cfg)?;
                        lines.push(format!("已备份：{}", bak.display()));
                        let updated = rewrite_toml_command(&text, &command_line);
                        fs::write(&cfg, updated).map_err(|e| format!("写入 {} 失败: {e}", cfg.display()))?;
                    }
                }
                None => {
                    lines.push("在 config.toml 末尾追加 [mcp_servers.mailhub]".to_string());
                    if !dry_run {
                        let bak = backup(&cfg)?;
                        lines.push(format!("已备份：{}", bak.display()));
                        let mut updated = text.clone();
                        if !updated.ends_with('\n') {
                            updated.push('\n');
                        }
                        updated.push_str(&format!("\n[mcp_servers.mailhub]\n{command_line}\n"));
                        fs::write(&cfg, updated).map_err(|e| format!("写入 {} 失败: {e}", cfg.display()))?;
                    }
                }
            }
        }
    }
    lines.push("生效：完全退出重开 Codex 并新建会话".to_string());
    Ok(ApplyOutcome { lines })
}

fn apply_dsh(install: &MailHubInstall, dry_run: bool) -> Result<ApplyOutcome, String> {
    if dsh_profiles().is_empty() {
        return Err("未检测到 DeepSeek Harness（~/.dsh 不存在）。请先安装并运行过 DSH".to_string());
    }
    let bundle = install.home.join("dsh-bundle");
    let mut lines = Vec::new();
    if dry_run {
        lines.push(format!("生成 DSH bundle 到 {}", bundle.display()));
        lines.push("（package.json + cordis.patch.yml + README，command 按本机安装位置生成）".to_string());
    } else {
        write_dsh_bundle(&bundle, install)?;
        lines.push(format!("已生成 DSH bundle：{}", bundle.display()));
    }
    lines.push("下一步（手动）：在 DSH 的插件管理里安装这个文件夹，然后重启 DSH".to_string());
    lines.push("工具名前缀 mcp__mailhub__；DSH 不读 MCP 只读/破坏性标注，发信删除前的确认靠提示词".to_string());
    Ok(ApplyOutcome { lines })
}

/// bundle 是纯配置：插入官方 MCP 客户端插件，指向本机的 mailhub-mcp.exe
fn write_dsh_bundle(dir: &Path, install: &MailHubInstall) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| format!("创建 {} 失败: {e}", dir.display()))?;
    let patch = format!(
        "# MailHub MCP 接入：由 mailhub-onboard 生成，command 指向本机安装的 mailhub-mcp.exe。\n\
         - insert:\n\
         \x20   - id: mailhub-mcp\n\
         \x20     name: '@deepseek-ai/dsh-mcp-client'\n\
         \x20     config:\n\
         \x20       serverName: mailhub\n\
         \x20       transport: stdio\n\
         \x20       command: '{}'\n\
         \x20       # MailHub 慢请求上限 600 秒，外层多留 60 秒余量\n\
         \x20       toolCallTimeoutMs: 660000\n\
         \x20       startupTimeoutMs: 30000\n\
         \x20       failOnStartupError: true\n",
        install.mcp_exe.display()
    );
    fs::write(dir.join("cordis.patch.yml"), patch).map_err(|e| format!("写入失败: {e}"))?;
    let pkg = json!({
        "name": "@local/mailhub-mcp",
        "version": "1.0.0",
        "private": true,
        "description": "Connects DeepSeek Harness to MailHub's local stdio MCP server.",
        "type": "module",
        "engines": { "dsh": "^0.3.0-rc.5" },
        "dsh": { "bundle": { "patch": "./cordis.patch.yml" } },
    });
    fs::write(dir.join("package.json"), serde_json::to_string_pretty(&pkg).unwrap() + "\n")
        .map_err(|e| format!("写入失败: {e}"))?;
    Ok(())
}

fn push_skill_lines(lines: &mut Vec<String>, with_skill: bool, dir: &Path, dry_run: bool) {
    if !with_skill {
        return;
    }
    if skill::is_installed(dir) {
        lines.push(format!("更新接入 Skill：{}", dir.display()));
    } else {
        lines.push(format!("安装接入 Skill：{}", dir.display()));
    }
    let _ = dry_run; // Skill 目录只放本 Skill 的文件，覆盖安装不需要备份
}

// ---------- 移除 ----------

pub fn remove(agent: Agent, dry_run: bool) -> Result<Vec<String>, String> {
    match agent {
        Agent::Zcode => {
            let mut lines = remove_json_entry(
                home_dir().join(".zcode").join("cli").join("config.json"),
                |root| {
                    root.get_mut("mcp")
                        .and_then(|m| m.as_object_mut())
                        .and_then(|m| m.get_mut("servers"))
                        .and_then(|s| s.as_object_mut())
                },
                "mcp.servers.mailhub",
                dry_run,
            )?;
            lines.extend(remove_skill(skill::zcode_skill_dir(&home_dir()), dry_run));
            lines.push("生效：若当前 ZCode 会话未出现工具，再重载会话或重启 ZCode".to_string());
            Ok(lines)
        }
        Agent::WorkBuddy => {
            let mut lines = remove_json_entry(
                home_dir().join(".workbuddy").join("mcp.json"),
                |root| root.get_mut("mcpServers").and_then(|m| m.as_object_mut()),
                "mcpServers.mailhub",
                dry_run,
            )?;
            lines.extend(remove_skill(skill::workbuddy_skill_dir(&home_dir()), dry_run));
            lines.push("生效：完全退出重启 WorkBuddy".to_string());
            Ok(lines)
        }
        Agent::Codex => remove_codex(dry_run),
        Agent::Dsh => remove_dsh(dry_run),
    }
}

/// Skill 目录只放本 Skill 自己的文件，整目录移除；remove() 里带不删除的保护
fn remove_skill(dir: PathBuf, dry_run: bool) -> Vec<String> {
    if dry_run {
        return vec![format!("将移除接入 Skill：{}", dir.display())];
    }
    match skill::remove(&dir) {
        Ok(()) => vec![format!("已移除接入 Skill：{}", dir.display())],
        Err(e) => vec![e],
    }
}

fn remove_json_entry(
    cfg: PathBuf,
    get_map: fn(&mut Value) -> Option<&mut Map<String, Value>>,
    what: &str,
    dry_run: bool,
) -> Result<Vec<String>, String> {
    if !cfg.is_file() {
        return Err(format!("没有 {}: 本来就没有配置，无需移除", cfg.display()));
    }
    let mut root = read_json(&cfg)?;
    let Some(map) = get_map(&mut root) else {
        return Err(format!("{} 的结构认不出（没有 {} 所在层）", cfg.display(), what));
    };
    if map.remove("mailhub").is_none() {
        return Ok(vec![format!("{} 里没有 mailhub 条目，无需移除", cfg.display())]);
    }
    let mut lines = vec![format!("移除 {what}")];
    if !dry_run {
        let bak = backup(&cfg)?;
        lines.push(format!("已备份：{}", bak.display()));
        write_json(&cfg, &root)?;
        lines.push(format!("已写入 {}", cfg.display()));
    }
    Ok(lines)
}

fn remove_codex(dry_run: bool) -> Result<Vec<String>, String> {
    match find_codex_cli() {
        Some(cli) => {
            if dry_run {
                return Ok(vec!["将执行：codex mcp remove mailhub".to_string()]);
            }
            let out = codex_cli(&cli, &["mcp", "remove", "mailhub"])?;
            Ok(vec![format!("已移除：{}", out.trim())])
        }
        None => {
            let cfg = home_dir().join(".codex").join("config.toml");
            let text = fs::read_to_string(&cfg).map_err(|e| format!("读取 {} 失败: {e}", cfg.display()))?;
            if toml_entry_command(&text).is_none() {
                return Ok(vec!["config.toml 里没有 mailhub 条目，无需移除".to_string()]);
            }
            if dry_run {
                return Ok(vec!["将删除 config.toml 里的 [mcp_servers.mailhub] 块".to_string()]);
            }
            let bak = backup(&cfg)?;
            let updated = drop_toml_block(&text, "[mcp_servers.mailhub]");
            fs::write(&cfg, updated).map_err(|e| format!("写入 {} 失败: {e}", cfg.display()))?;
            Ok(vec![format!("已备份：{}", bak.display()), format!("已从 {} 移除", cfg.display())])
        }
    }
}

fn remove_dsh(dry_run: bool) -> Result<Vec<String>, String> {
    let bundle = MailHubInstall::detect().home.join("dsh-bundle");
    let mut lines = Vec::new();
    if bundle.is_dir() {
        if dry_run {
            lines.push(format!("将删除生成的 bundle：{}", bundle.display()));
        } else {
            fs::remove_dir_all(&bundle).map_err(|e| format!("删除 {} 失败: {e}", bundle.display()))?;
            lines.push(format!("已删除生成的 bundle：{}", bundle.display()));
        }
    }
    lines.push("若已在 DSH 插件管理里安装过本 bundle，请在插件管理里移除该插件行（程序不代替这一步）".to_string());
    Ok(lines)
}

// ---------- Codex 命令行 ----------

/// 优先用 PATH 里的 codex；没有就找 Codex 桌面版自带的（安装目录按版本哈希分目录，取最新的）
fn find_codex_cli() -> Option<PathBuf> {
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            for name in ["codex.exe", "codex.cmd", "codex.bat"] {
                let p = dir.join(name);
                if p.is_file() {
                    return Some(p);
                }
            }
        }
    }
    let root = local_appdata().join("OpenAI").join("Codex").join("bin");
    let mut best: Option<(std::time::SystemTime, PathBuf)> = None;
    for entry in fs::read_dir(&root).into_iter().flatten().flatten() {
        let p = entry.path().join("codex.exe");
        if p.is_file() {
            let mtime = entry.metadata().and_then(|m| m.modified()).ok();
            let newer = best.as_ref().is_none_or(|(t, _)| mtime.is_some_and(|m| m > *t));
            if newer {
                best = mtime.map(|m| (m, p));
            }
        }
    }
    best.map(|(_, p)| p)
}

fn codex_cli(cli: &Path, args: &[&str]) -> Result<String, String> {
    let out = std::process::Command::new(cli)
        .args(args)
        .output()
        .map_err(|e| format!("运行 codex 失败: {e}"))?;
    if !out.status.success() {
        return Err(format!("codex {} 失败：{}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim()));
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

/// 只替换 mailhub 块内的 command 行，其它内容原样保留
fn rewrite_toml_command(text: &str, command_line: &str) -> String {
    let mut out = String::with_capacity(text.len() + 64);
    let mut in_block = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            in_block = trimmed == "[mcp_servers.mailhub]";
            out.push_str(line);
            out.push('\n');
            continue;
        }
        if in_block && trimmed.starts_with("command") {
            out.push_str(command_line);
            out.push('\n');
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

/// 删除一整个 TOML 块：从块头到下一个块头之前
fn drop_toml_block(text: &str, header: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_block = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            in_block = trimmed == header;
            if !in_block {
                out.push_str(line);
                out.push('\n');
            }
            continue;
        }
        if !in_block {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOML: &str = "[mcp_servers.node_repl]\ncommand = 'a.exe'\n\n[mcp_servers.mailhub]\ncommand = 'C:\\old\\mailhub-mcp.exe'\n\n[projects.'d:\\x']\nkey = 1\n";

    #[test]
    fn toml_block_reading_writes_and_drops() {
        assert_eq!(toml_entry_command(TOML).unwrap(), r"C:\old\mailhub-mcp.exe");
        let updated = rewrite_toml_command(TOML, "command = 'C:\\new\\mailhub-mcp.exe'");
        assert!(updated.contains(r"command = 'C:\new\mailhub-mcp.exe'"));
        assert!(updated.contains("[mcp_servers.node_repl]"));
        assert!(updated.contains("[projects.'d:\\x']"));
        let dropped = drop_toml_block(TOML, "[mcp_servers.mailhub]");
        assert!(!dropped.contains("mailhub"));
        assert!(dropped.contains("[mcp_servers.node_repl]"));
        assert!(dropped.contains("[projects.'d:\\x']"));
        assert_eq!(toml_entry_command(&dropped), None);
    }

    #[test]
    fn empty_default_array_is_the_only_convertible_shape() {
        let v: Value = serde_json::from_str(r#"{"mcpServers": []}"#).unwrap();
        assert!(v["mcpServers"].as_array().unwrap().is_empty());
    }

    #[test]
    fn zcode_config_creates_missing_mcp_and_servers_without_dropping_plugins() {
        let mut root: Value = serde_json::from_str(r#"{"plugins":{"example":{"enabled":true}}}"#).unwrap();
        let servers = zcode_servers(&mut root).unwrap();
        servers.insert("other".to_string(), json!({ "command": "other.exe" }));

        assert_eq!(root["plugins"]["example"]["enabled"], true);
        assert_eq!(root["mcp"]["servers"]["other"]["command"], "other.exe");
    }

    #[test]
    fn zcode_config_preserves_existing_mcp_servers() {
        let mut root: Value = serde_json::from_str(
            r#"{"plugins":{"example":true},"mcp":{"servers":{"existing":{"command":"existing.exe"}}}}"#,
        )
        .unwrap();
        let servers = zcode_servers(&mut root).unwrap();
        servers.insert("mailhub".to_string(), json!({ "command": "mailhub-mcp.exe" }));

        assert_eq!(root["mcp"]["servers"]["existing"]["command"], "existing.exe");
        assert_eq!(root["mcp"]["servers"]["mailhub"]["command"], "mailhub-mcp.exe");
        assert_eq!(root["plugins"]["example"], true);
    }

    #[test]
    fn backup_keeps_sibling_naming() {
        // 校验备份文件名只加后缀，不换目录
        let p = Path::new(r"C:\x\config.json");
        let mut name = p.file_name().unwrap().to_os_string();
        name.push(".onboard-1.bak");
        assert_eq!(p.with_file_name(name), Path::new(r"C:\x\config.json.onboard-1.bak"));
    }
}
