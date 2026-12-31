use clap::{Args, Parser, Subcommand};
use rc_core::{App, Item, Result, Risk};
use rc_platform_windows as win;
use rc_storage::{Store, report};
use rc_uninstaller as engine;
use std::{
    io::{self, IsTerminal, Write},
    path::PathBuf,
};
#[derive(Parser)]
#[command(
    name = "rustclean",
    version,
    about = "净卸 · Windows 软件卸载和可恢复的残留隔离"
)]
struct Cli {
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    cmd: Cmd,
}
#[derive(Args)]
struct Target {
    #[arg(required_unless_present = "path", conflicts_with = "path")]
    query: Option<String>,
    #[arg(long)]
    path: Option<PathBuf>,
}
impl Target {
    fn text(&self) -> &str {
        self.query
            .as_deref()
            .or_else(|| self.path.as_deref().and_then(|s| s.to_str()))
            .unwrap_or("")
    }
}
#[derive(Subcommand)]
enum Cmd {
    /// 已安装软件
    List {
        #[arg(long)]
        broken: bool,
        #[arg(long)]
        no_uninstaller: bool,
        /// 本地固定磁盘上的卸载 EXE 确认不存在
        #[arg(long)]
        missing_uninstaller: bool,
    },
    /// 模糊搜索名称、路径、发布者、拼音
    Search { query: String },
    /// 显示软件详情和卸载记录
    Info(Target),
    /// 列出该程序目录中仍在运行的进程
    Processes(Target),
    /// 扫描关联文件，允许输入已删除的软件名称
    Scan {
        #[command(flatten)]
        target: Target,
        #[arg(long, value_delimiter = ',')]
        drives: Vec<String>,
    },
    /// 预览或按序号隔离指定项目
    Clean {
        #[command(flatten)]
        target: Target,
        #[arg(long)]
        dry_run: bool,
        #[arg(long, value_delimiter = ',')]
        select: Vec<usize>,
    },
    /// 调用官方卸载程序，默认卸载后扫描残留。强制模式只隔离手动选择的项目
    Uninstall {
        #[command(flatten)]
        target: Target,
        #[arg(long, conflicts_with = "standard")]
        force: bool,
        #[arg(long)]
        standard: bool,
        #[arg(long)]
        dry_run: bool,
        #[arg(long, value_delimiter = ',', requires = "force")]
        select: Vec<usize>,
    },
    /// 隔离记录与恢复
    Quarantine {
        #[command(subcommand)]
        action: Recovery,
    },
    /// 操作日志与报告
    History {
        #[arg(long, default_value = "txt")]
        format: String,
    },
}
#[derive(Subcommand)]
enum Recovery {
    List,
    /// 预览到期且有内容校验的备份
    Expired,
    /// 复查并永久清理到期备份
    PurgeExpired {
        #[arg(long)]
        dry_run: bool,
    },
    Purge {
        id: String,
    },
    Restore {
        id: String,
    },
}
fn confirm(s: &str) -> Result<()> {
    if !io::stdin().is_terminal() {
        return Err("需要交互式终端确认，操作未执行".into());
    }
    eprint!("{s}\n输入 YES 确认，其他输入取消 > ");
    let _ = io::stderr().flush();
    let mut line = String::new();
    io::stdin()
        .read_line(&mut line)
        .map_err(|e| e.to_string())?;
    if line.trim() != "YES" {
        return Err("已取消".into());
    }
    Ok(())
}
fn apps(v: &[App], json: bool) {
    if json {
        println!("{}", serde_json::to_string_pretty(v).unwrap())
    } else {
        for a in v {
            println!(
                "{}\t{}\t{}\t{}\t{}\t{}",
                a.id,
                a.name,
                a.version,
                a.publisher,
                a.size(),
                a.folder()
            )
        }
    }
}
fn show(rows: &[Item], json: bool) {
    if json {
        println!("{}", serde_json::to_string_pretty(rows).unwrap())
    } else {
        for (i, r) in rows.iter().enumerate() {
            println!(
                "{}  {:?}  {}  {}  {}",
                i + 1,
                r.risk,
                rc_core::human(r.bytes),
                r.path.display(),
                r.reason
            )
        }
        eprintln!("共 {} 项，隔离前需核实归属。", rows.len())
    }
}
fn choose(a: &App, all: &[App], select: &[usize], dry: bool, json: bool) -> Result<()> {
    let rows = engine::discover(a, all, &[], &rc_core::Progress::default());
    show(&rows, json);
    if dry || select.is_empty() {
        return Ok(());
    }
    let mut picked = Vec::new();
    for n in select {
        let row = rows.get(n.wrapping_sub(1)).ok_or("序号无效")?;
        if row.risk == Risk::Protected {
            return Err("包含保护项目".into());
        }
        if !picked.contains(row) {
            picked.push(row.clone())
        }
    }
    let paths = picked
        .iter()
        .map(|i| i.path.display().to_string())
        .collect::<Vec<_>>()
        .join("\n");
    confirm(&format!(
        "将以下文件移至隔离区，HKCU 配置键在原位置改名备份，可能包含个人数据\n{paths}"
    ))?;
    for id in engine::quarantine(a, &picked)? {
        eprintln!("已隔离 {id}")
    }
    Ok(())
}
pub fn run() -> Result<()> {
    let cli = Cli::parse();
    let json = cli.json;
    match cli.cmd {
        Cmd::List {
            broken,
            no_uninstaller,
            missing_uninstaller,
        } => apps(
            &win::list()
                .into_iter()
                .filter(|a| {
                    (!broken || a.missing() || a.missing_uninstaller.is_some())
                        && (!no_uninstaller || a.command.is_empty())
                        && (!missing_uninstaller || a.missing_uninstaller.is_some())
                })
                .collect::<Vec<_>>(),
            json,
        ),
        Cmd::Search { query } => apps(
            &win::list()
                .into_iter()
                .filter(|a| a.matches(&query))
                .collect::<Vec<_>>(),
            json,
        ),
        Cmd::Processes(t) => {
            let path = if let Some(p) = &t.path {
                p.canonicalize().map_err(|e| e.to_string())?
            } else {
                win::resolve(&win::list(), t.text())?
                    .location
                    .ok_or("没有安装路径，请指定 --path")?
            };
            let rows = win::process::running(&[path])?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(
                        &rows
                            .iter()
                            .map(|p| serde_json::json!({"pid":p.pid,"image":p.image}))
                            .collect::<Vec<_>>()
                    )
                    .unwrap()
                )
            } else {
                for p in rows {
                    println!("{}", p.label())
                }
            }
        }
        Cmd::Info(t) => {
            let a = win::resolve(&win::list(), t.text())?;
            if !json {
                println!("{}\n{}", win::registry_path(&a), a.command)
            }
            apps(&[a], json)
        }
        Cmd::Scan { target, drives } => {
            let all = win::list();
            let a = engine::identify(target.text(), &all, true)?;
            let roots = drives
                .iter()
                .map(|s| {
                    let s = s.trim_end_matches(':');
                    if s.len() == 1 && s.as_bytes()[0].is_ascii_alphabetic() {
                        Ok(PathBuf::from(format!("{s}:\\")))
                    } else {
                        Err("盘符格式示例 --drives C,D".into())
                    }
                })
                .collect::<Result<Vec<_>>>()?;
            show(
                &engine::discover(&a, &all, &roots, &rc_core::Progress::default()),
                json,
            )
        }
        Cmd::Clean {
            target,
            select,
            dry_run,
        } => {
            let all = win::list();
            choose(
                &engine::identify(target.text(), &all, true)?,
                &all,
                &select,
                dry_run,
                json,
            )?
        }
        Cmd::Uninstall {
            target,
            force,
            standard,
            dry_run,
            select,
        } => {
            let all = win::list();
            let a = win::resolve(&all, target.text())?;
            if force {
                return choose(&a, &all, &select, dry_run, json);
            }
            let cmd = engine::preview(&a)?;
            if let Some(path) = &a.location {
                for p in win::process::running(std::slice::from_ref(path))? {
                    eprintln!("仍在运行，请先保存工作  {}", p.label())
                }
            }
            if dry_run {
                if json {
                    apps(&[a], true)
                } else {
                    println!("{}  {cmd}", a.name)
                }
                return Ok(());
            }
            confirm(&format!(
                "即将运行 {} 的卸载程序\n{cmd}\n请保存工作。官方卸载器的改动可能无法恢复。",
                a.name
            ))?;
            eprintln!("{}", engine::official(&a)?);
            if !standard {
                show(
                    &engine::discover(&a, &win::list(), &[], &rc_core::Progress::default()),
                    json,
                )
            }
        }
        Cmd::Quarantine { action } => {
            let db = Store::open()?;
            match action {
                Recovery::Expired | Recovery::PurgeExpired { .. } => {
                    let days = rc_storage::settings()?.retention_days;
                    let now = rc_core::now();
                    let rows = rc_quarantine::due(&db.read(true)?, days, now);
                    println!("{}", report(&rows, if json { "json" } else { "txt" })?);
                    if !rows.is_empty()
                        && matches!(action, Recovery::PurgeExpired { dry_run: false })
                    {
                        confirm(&format!(
                            "永久清空以上 {} 项已满 {days} 天的备份？无法撤销。",
                            rows.len()
                        ))?;
                        eprintln!("{}", rc_quarantine::purge_batch(&db, &rows, days, now)?)
                    }
                }
                Recovery::List => println!(
                    "{}",
                    report(&db.read(true)?, if json { "json" } else { "txt" })?
                ),
                Recovery::Purge { id } => {
                    let row = db
                        .read(true)?
                        .into_iter()
                        .find(|r| r.id == id)
                        .ok_or("没有此项")?;
                    confirm(&format!(
                        "永久删除隔离备份，无法撤销！\n原位置 {}\n备份位置 {}",
                        row.source, row.destination
                    ))?;
                    rc_quarantine::purge(&db, &id)?
                }
                Recovery::Restore { id } => {
                    confirm(&format!("恢复隔离记录 {id}？"))?;
                    rc_quarantine::restore(&db, &id)?
                }
            }
        }
        Cmd::History { format } => println!(
            "{}",
            report(
                &Store::open()?.read(false)?,
                if json { "json" } else { &format }
            )?
        ),
    }
    Ok(())
}
#[test]
fn check_cli() {
    use clap::CommandFactory;
    Cli::command().debug_assert();
    assert!(
        Cli::try_parse_from([
            "rustclean",
            "uninstall",
            "--path",
            "D:\\sample",
            "--force",
            "--dry-run"
        ])
        .is_ok()
    );
    assert!(Cli::try_parse_from(["rustclean", "clean"]).is_err());
}
