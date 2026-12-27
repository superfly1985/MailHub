//! MailHub 官方接入程序：把 MailHub 客户端、接入 Skill 和当前 Agent 的本机 MCP 配置
//! 一次接入。只做本机检测、配置备份/写入和只读验证，不收集邮箱授权码、不碰云端账号。

mod adapters;
mod dl;
mod probe;
mod skill;

use adapters::{Agent, MailHubInstall};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = run(&args);
    std::process::exit(code);
}

const EXIT_ERROR: i32 = 1;

fn flags(args: &[String]) -> (bool, bool, bool, bool, bool) {
    (
        args.iter().any(|a| a == "--dry-run"),
        args.iter().any(|a| a == "--confirm"),
        args.iter().any(|a| a == "--live"),
        args.iter().any(|a| a == "--no-skill"),
        args.iter().any(|a| a == "--no-install-client"),
    )
}

fn run(args: &[String]) -> i32 {
    let (dry_run, confirm, live, no_skill, no_install_client) = flags(args);
    let cmd = args.first().map(String::as_str).unwrap_or("");
    let install = MailHubInstall::detect();
    let rest: Vec<String> = args.iter().skip(1).cloned().collect();

    let result = match cmd {
        "check" => cmd_check(&install),
        "agents" => cmd_agents(&install),
        "install-and-configure" => cmd_install(&install, rest.first(), dry_run, confirm, !no_skill, no_install_client),
        "verify" => cmd_verify(&install, rest.first(), live),
        "remove" => cmd_remove(rest.first(), dry_run, confirm),
        "diagnose" => cmd_diagnose(&install),
        "" | "help" | "--help" | "-h" => {
            print_help();
            return 0;
        }
        other => {
            println!("不认识的命令 {other}。");
            print_help();
            return EXIT_ERROR;
        }
    };

    match result {
        Ok(()) => 0,
        Err(CmdError::Failed(msg)) => {
            println!("失败：{msg}");
            EXIT_ERROR
        }
    }
}

enum CmdError {
    Failed(String),
}

impl From<String> for CmdError {
    fn from(msg: String) -> Self {
        Self::Failed(msg)
    }
}

fn print_help() {
    println!(
        "MailHub 官方接入程序 {} —— 把 MailHub、接入 Skill 和本机 MCP 配置一次接入。\n\
         \n\
         用法：\n\
         \x20 mailhub-onboard check                              检查本机 MailHub 安装和 MCP 程序\n\
         \x20 mailhub-onboard agents                             看四个首发 Agent 的接入状态\n\
         \x20 mailhub-onboard install-and-configure <agent>      接入指定 Agent（zcode / workbuddy / codex / dsh）\n\
         \x20     先用 --dry-run 看变更清单，用户确认后加 --confirm 执行\n\
         \x20     --no-skill 不装接入 Skill；--no-install-client 仅阻止残留接入程序重装缺失的 MailHub\n\
         \x20 mailhub-onboard verify <agent|all> [--live]        验证 MCP 程序和配置；--live 额外做一次只读调用\n\
         \x20 mailhub-onboard remove <agent> [--confirm]         移除本程序添加的 mailhub 配置（先备份）\n\
         \x20 mailhub-onboard diagnose                           输出脱敏的诊断信息\n\
         \n\
         邮箱账号不由本程序收集：接入完成后用 mail_account_add 由用户在会话里提供邮箱地址和授权码。",
        env!("CARGO_PKG_VERSION")
    );
}

fn cmd_check(install: &MailHubInstall) -> Result<(), CmdError> {
    println!("MailHub 安装目录：{}", install.home.display());
    if install.main_exe.is_some() {
        println!("  主程序 MailHub.exe：存在");
    } else {
        println!("  主程序 MailHub.exe：未找到（本目录还没安装过客户端）");
    }
    if !install.mcp_exe.is_file() {
        println!("  MCP 程序：不存在（{}）", install.mcp_exe.display());
        return Err(CmdError::Failed("MCP 程序不存在".to_string()));
    }
    let p = probe::probe(&install.mcp_exe, false);
    if p.ok {
        println!("  MCP 程序：正常，服务版本 {}，{} 个工具", p.version, p.tools.len());
        Ok(())
    } else {
        let error = p.error.unwrap_or_else(|| "工具清单不完整".to_string());
        println!("  MCP 程序：存在但探测失败（{error}）");
        Err(CmdError::Failed(error))
    }
}

fn cmd_agents(install: &MailHubInstall) -> Result<(), CmdError> {
    for r in adapters::detect_all(install) {
        println!("\n[{}] {}", r.agent, if r.detected { "本机存在" } else { "未检测到" });
        println!("  {}", r.detail);
        if let Some(path) = &r.config_path {
            println!("  配置文件：{}", path.display());
        }
        let entry = match &r.entry {
            adapters::EntryState::Missing => "未配置 mailhub".to_string(),
            adapters::EntryState::Match(cmd) => format!("已配置，command 指向当前安装（{cmd}）"),
            adapters::EntryState::Different(cmd) => format!("已配置，但 command 指向别处：{cmd}（建议重新接入）"),
        };
        println!("  mailhub 条目：{entry}");
        match r.skill {
            Some(true) => println!("  接入 Skill：已安装"),
            Some(false) => println!("  接入 Skill：未安装"),
            None => {}
        }
        for n in &r.notes {
            println!("  注意：{n}");
        }
    }
    println!("\n接入某一家：mailhub-onboard install-and-configure <agent> --dry-run 先看变更，确认后加 --confirm。");
    Ok(())
}

fn cmd_install(
    install: &MailHubInstall,
    agent_arg: Option<&String>,
    dry_run: bool,
    confirm: bool,
    with_skill: bool,
    no_install_client: bool,
) -> Result<(), CmdError> {
    let Some(arg) = agent_arg else {
        println!("缺少 agent 参数：zcode / workbuddy / codex / dsh");
        return Err(CmdError::Failed(String::new()));
    };
    let Some(agent) = Agent::parse(arg) else {
        return Err(CmdError::Failed(format!(
            "不认识的 agent {arg}。可用：zcode、workbuddy、codex、dsh"
        )));
    };

    // 第一步：客户端必须先就位，后面的 MCP 配置才有意义
    if install.main_exe.is_none() {
        println!("这台电脑还没安装 MailHub 客户端。");
        if no_install_client {
            return Err(CmdError::Failed(format!(
                "请先从官方下载页安装：https://mailhub-backup.meta-qa.cn/downloads/ ，装好后重新运行本命令"
            )));
        }
        if !confirm {
            let manifest = dl::latest().map_err(|e| {
                CmdError::Failed(format!("{e}。可手动从 https://mailhub-backup.meta-qa.cn/downloads/ 下载安装后重试"))
            })?;
            let platform = manifest
                .platforms
                .get("windows-x86_64")
                .ok_or_else(|| CmdError::Failed("版本信息里没有 windows-x86_64 的安装包".to_string()))?;
            println!("将执行（未写入任何文件）：");
            println!("  下载并核对 SHA-256（版本 {}）后静默安装（/S）", manifest.version);
            println!("  来源：{}", platform.url);
            println!("  校验：安装包 SHA-256 与官方清单比对");
            println!("\n确认没问题后，加 --confirm 重新运行本命令。装完再重新运行本命令继续配置。");
            return Ok(());
        }
        let manifest = dl::latest()?;
        let platform = manifest
            .platforms
            .get("windows-x86_64")
            .ok_or_else(|| CmdError::Failed("版本信息里没有 windows-x86_64 的安装包".to_string()))?;
        let path = dl::download_verified(&platform.url, platform.sha256.as_deref(), &manifest.version)?;
        let status = std::process::Command::new(&path)
            .arg("/S")
            .status()
            .map_err(|e| format!("启动安装程序失败: {e}"))?;
        if !status.success() {
            return Err(format!("安装程序失败，退出状态：{status}").into());
        }
        for name in ["MailHub.exe", "bin/mailhub-mcp.exe", "bin/mailhub-onboard.exe"] {
            if !install.home.join(name).is_file() {
                return Err(format!(
                    "安装已结束，但找不到 {}；请检查安装结果",
                    install.home.join(name).display()
                ).into());
            }
        }
        println!("安装包已下载、SHA-256 核对通过并安装完成。");
        println!("接下来重跑本命令继续配置当前 Agent。");
        return Ok(());
    }
    if !install.mcp_exe.is_file() {
        return Err(CmdError::Failed(format!(
            "MCP 程序不存在：{}。安装可能不完整，建议重装 MailHub",
            install.mcp_exe.display()
        )));
    }

    // 第二步：确认 MCP 程序本身正常（13 个工具都能列出来）
    let p = probe::probe(&install.mcp_exe, false);
    if !p.ok {
        return Err(CmdError::Failed(format!(
            "MCP 程序探测失败：{}。先解决它，再继续配置",
            p.error.unwrap_or_default()
        )));
    }
    println!("MCP 程序正常：版本 {}，{} 个工具", p.version, p.tools.len());

    // 第三步：写配置 + 装 Skill。没有 --confirm 一律只做演练，绝不真写
    let effective_dry = dry_run || !confirm;
    let outcome = adapters::apply(agent, install, effective_dry, with_skill)?;
    if effective_dry {
        println!("【演练模式】将执行（未写入任何文件）：");
    }
    for l in &outcome.lines {
        println!("  {l}");
    }
    if effective_dry {
        println!("\n确认没问题后，加 --confirm 重新运行本命令完成写入。");
        return Ok(());
    }

    // 第四步：配置和 MCP 都必须实际通过验证才报告成功
    println!("\n只读验证：");
    let reports = adapters::detect_all(install);
    let report = reports.iter().find(|r| r.agent == agent.label());
    if !report.is_some_and(|r| matches!(&r.entry, adapters::EntryState::Match(_))) {
        return Err(CmdError::Failed(format!("{} 配置写入后没有指向当前 MailHub 安装", agent.label())));
    }
    let p = probe::probe(&install.mcp_exe, false);
    if !p.ok {
        return Err(CmdError::Failed(format!(
            "MCP 写入后探测失败：{}",
            p.error.unwrap_or_else(|| "工具清单不完整".to_string())
        )));
    }
    println!("  MCP 程序：{} 个工具可用（服务版本 {}）", p.tools.len(), p.version);
    Ok(())
}

fn cmd_verify(install: &MailHubInstall, agent_arg: Option<&String>, live: bool) -> Result<(), CmdError> {
    let reports = adapters::detect_all(install);
    let targets: Vec<Agent> = match agent_arg {
        Some(a) if a.eq_ignore_ascii_case("all") => reports.iter().filter(|r| r.detected).filter_map(|r| Agent::parse(r.agent)).collect(),
        Some(a) => vec![Agent::parse(a).ok_or_else(|| CmdError::Failed(format!("不认识的 agent {a}")))?],
        None => return Err(CmdError::Failed("缺少 agent 参数：agent 名或 all".to_string())),
    };
    if targets.is_empty() {
        return Err(CmdError::Failed("没有检测到可验证的 Agent；请指定一个 Agent 或先安装/启动 Agent".to_string()));
    }
    if !install.mcp_exe.is_file() {
        return Err(CmdError::Failed(format!("MCP 程序不存在：{}", install.mcp_exe.display())));
    }
    let mut failures = Vec::new();
    for agent in targets {
        let label = agent.label();
        let report = reports.iter().find(|r| r.agent == label);
        println!("\n[{label}]");
        let configured = report.is_some_and(|r| matches!(&r.entry, adapters::EntryState::Match(_)));
        match report.map(|r| &r.entry) {
            Some(adapters::EntryState::Match(cmd)) => println!("  配置：已配置（{cmd}）"),
            Some(adapters::EntryState::Different(cmd)) => println!("  配置：command 指向别处（{cmd}）——先重新接入再验证"),
            _ => println!("  配置：未配置——先跑 install-and-configure"),
        }
        if !configured {
            failures.push(format!("{label} 未正确配置"));
        }
        let p = probe::probe(&install.mcp_exe, live);
        if p.ok {
            println!("  MCP 程序：{} 个工具可用（服务版本 {}）", p.tools.len(), p.version);
            if live {
                match p.live_ok {
                    Some(true) => println!("  只读调用 mail_accounts：成功（会顺带把 MailHub 拉到托盘）"),
                    Some(false) => {
                        println!("  只读调用 mail_accounts：返回错误，检查 MailHub 是否打开");
                        failures.push(format!("{label} 只读调用失败"));
                    }
                    None => {
                        println!("  只读调用 mail_accounts：未收到响应");
                        failures.push(format!("{label} 只读调用未完成"));
                    }
                }
            }
        } else {
            let error = p.error.unwrap_or_else(|| "工具清单不完整".to_string());
            println!("  MCP 程序：探测失败（{error}）");
            failures.push(format!("{label} MCP 探测失败"));
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(CmdError::Failed(format!("验证未通过：{}", failures.join("；"))))
    }
}

fn cmd_remove(agent_arg: Option<&String>, dry_run: bool, confirm: bool) -> Result<(), CmdError> {
    let Some(arg) = agent_arg else {
        return Err(CmdError::Failed("缺少 agent 参数：zcode / workbuddy / codex / dsh".to_string()));
    };
    let Some(agent) = Agent::parse(arg) else {
        return Err(CmdError::Failed(format!("不认识的 agent {arg}")));
    };
    // 没有 --confirm 一律只做演练，绝不真删
    let effective_dry = dry_run || !confirm;
    let lines = adapters::remove(agent, effective_dry)?;
    if effective_dry {
        println!("【演练模式】将执行（未写入任何文件）：");
        for l in &lines {
            println!("  {l}");
        }
        println!("\n确认没问题后，加 --confirm 重新运行本命令完成移除。");
        return Ok(());
    }
    for l in &lines {
        println!("  {l}");
    }
    Ok(())
}

fn cmd_diagnose(install: &MailHubInstall) -> Result<(), CmdError> {
    println!("== MailHub ==");
    println!("安装目录：{}", install.home.display());
    println!("MCP 程序：{}（{}）", install.mcp_exe.display(), if install.mcp_exe.is_file() { "存在" } else { "缺失" });
    println!("主程序：{}", install.main_exe.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| "未找到".into()));
    if let Ok(data) = std::fs::read_to_string(install.home.join("data-location.json")) {
        // 只报数据目录位置，不读里面的凭据类内容
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&data) {
            if let Some(dir) = v["dir"].as_str() {
                println!("数据目录：{dir}");
            }
        }
    }
    if install.mcp_exe.is_file() {
        let p = probe::probe(&install.mcp_exe, false);
        if p.ok {
            println!("MCP 探测：正常，版本 {}，{} 个工具", p.version, p.tools.len());
        } else {
            println!("MCP 探测：失败（{}）", p.error.unwrap_or_default());
        }
    }
    println!("\n== 各 Agent ==");
    for r in adapters::detect_all(install) {
        println!("[{}] {}；{}", r.agent, r.detail, r.notes.join("；"));
    }
    println!("\n== 官方下载源 ==");
    match dl::latest() {
        Ok(m) => println!("可达，最新版本 {}", m.version),
        Err(e) => println!("不可达：{e}"),
    }
    Ok(())
}
