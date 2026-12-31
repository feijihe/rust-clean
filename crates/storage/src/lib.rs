use rc_core::{Result, now};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Settings {
    pub theme: String,
    pub language: String,
    pub retention_days: u32,
    pub auto_purge_since: Option<u64>,
    pub other_users: bool,
    pub rules: Vec<Rule>,
}
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Rule {
    pub name: String,
    pub paths: Vec<PathBuf>,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: "system".into(),
            language: "zh-CN".into(),
            retention_days: 30,
            auto_purge_since: None,
            other_users: false,
            rules: vec![],
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Record {
    pub id: String,
    pub at: u64,
    pub stage: String,
    pub source: String,
    pub destination: String,
    pub detail: String,
}
#[derive(Serialize, Deserialize, Debug)]
pub struct Receipt {
    pub app: String,
    pub stamp: Option<(u64, u64, u64)>,
    pub bytes: u64,
    pub fingerprint: Option<String>,
}
impl Record {
    pub fn age_days(&self, at: u64) -> u64 {
        at.saturating_sub(self.at) / 86400
    }
    pub fn expired(&self, days: u32, at: u64) -> bool {
        self.stage == "隔离"
            && days > 0
            && self.at > 0
            && self.age_days(at) >= u64::from(days)
            && self
                .receipt()
                .is_ok_and(|r| r.fingerprint.is_some() && r.stamp.is_some())
    }
    pub fn summary(&self, at: u64) -> String {
        let age = match self.age_days(at) {
            0 => "24 小时内".into(),
            d => format!("{d} 天前"),
        };
        if self.stage.starts_with("安装记录")
            && let Ok(k) = serde_json::from_str::<rc_core::Registration>(&self.detail)
        {
            return format!("{}  ·  卸载登记  ·  {age}", k.name);
        }
        if self.stage.starts_with("注册表")
            && let Ok(k) = serde_json::from_str::<rc_core::RegistryTarget>(&self.detail)
        {
            return format!("{}  ·  {}  ·  {age}", k.publisher, k.product);
        }
        match self.receipt() {
            Ok(r) => format!(
                "{}  ·  {}  ·  {}{}",
                r.app,
                rc_core::human(r.bytes),
                age,
                if r.fingerprint.is_some() {
                    ""
                } else {
                    "  ·  旧版备份"
                }
            ),
            Err(_) => format!("{age}  ·  {}", self.detail),
        }
    }
    pub fn receipt(&self) -> Result<Receipt> {
        if self.detail.starts_with('[') {
            let (app, stamp, bytes) = serde_json::from_str(&self.detail).map_err(err)?;
            Ok(Receipt {
                app,
                stamp,
                bytes,
                fingerprint: None,
            })
        } else {
            serde_json::from_str(&self.detail).map_err(err)
        }
    }
}
#[test]
fn old_receipts_remain_restorable() {
    let db = Store::at(Path::new(":memory:")).unwrap();
    db.log(
        "old",
        "隔离",
        "source",
        "destination",
        r#"["Example",[1,2,3],1024]"#,
    )
    .unwrap();
    let receipt = db.read(true).unwrap()[0].receipt().unwrap();
    assert_eq!(receipt.bytes, 1024);
    assert_eq!(receipt.stamp, Some((1, 2, 3)));
    assert!(receipt.fingerprint.is_none());
    assert!(!db.read(true).unwrap()[0].expired(30, now() + 31 * 86400));
}
pub fn home() -> Result<PathBuf> {
    let exe = std::env::current_exe().map_err(err)?;
    let dir = exe.parent().ok_or("找不到程序目录")?;
    if dir.join("portable.flag").is_file() {
        return Ok(dir.join("RustCleanData"));
    }
    Ok(
        PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or("未找到 LocalAppData")?)
            .join("RustClean"),
    )
}
fn err(e: impl ToString) -> String {
    e.to_string()
}
pub fn settings() -> Result<Settings> {
    let p = home()?.join("settings.toml");
    if !p.try_exists().map_err(err)? {
        return Ok(Settings::default());
    }
    toml::from_str(&std::fs::read_to_string(p).map_err(err)?).map_err(err)
}
pub fn save(s: &Settings) -> Result<()> {
    let dir = home()?;
    std::fs::create_dir_all(&dir).map_err(err)?;
    let tmp = dir.join("settings.tmp");
    std::fs::write(&tmp, toml::to_string_pretty(s).map_err(err)?).map_err(err)?;
    std::fs::rename(tmp, dir.join("settings.toml")).map_err(err)
}
pub struct Store(Connection);
impl Store {
    pub fn open() -> Result<Self> {
        let dir = home()?;
        std::fs::create_dir_all(&dir).map_err(err)?;
        Self::at(&dir.join("rustclean.db"))
    }
    pub fn at(path: &Path) -> Result<Self> {
        let db = Connection::open(path).map_err(err)?;
        db.execute_batch("CREATE TABLE IF NOT EXISTS events (seq INTEGER PRIMARY KEY, id TEXT NOT NULL, at INTEGER NOT NULL, stage TEXT NOT NULL, source TEXT NOT NULL, destination TEXT NOT NULL, detail TEXT NOT NULL); CREATE INDEX IF NOT EXISTS events_id ON events(id);").map_err(err)?;
        Ok(Self(db))
    }
    pub fn log(&self, id: &str, stage: &str, src: &str, dst: &str, detail: &str) -> Result<()> {
        self.0
            .execute(
                "INSERT INTO events(id,at,stage,source,destination,detail) VALUES(?,?,?,?,?,?)",
                params![id, now(), stage, src, dst, detail],
            )
            .map_err(err)?;
        Ok(())
    }
    pub fn read(&self, active: bool) -> Result<Vec<Record>> {
        let select = if active {
            "SELECT id,at,stage,source,destination,detail FROM events WHERE seq IN (SELECT max(seq) FROM events GROUP BY id) AND stage IN ('隔离','移动中','恢复中','注册表隔离','注册表移动中','安装记录移除中','安装记录隔离') ORDER BY seq DESC"
        } else {
            "SELECT id,at,stage,source,destination,detail FROM events ORDER BY seq DESC"
        };
        let mut q = self.0.prepare(select).map_err(err)?;
        q.query_map([], |r| {
            Ok(Record {
                id: r.get(0)?,
                at: r.get(1)?,
                stage: r.get(2)?,
                source: r.get(3)?,
                destination: r.get(4)?,
                detail: r.get(5)?,
            })
        })
        .map_err(err)?
        .collect::<std::result::Result<_, _>>()
        .map_err(err)
    }
}
pub fn report(rows: &[Record], fmt: &str) -> Result<String> {
    if fmt == "json" {
        return serde_json::to_string_pretty(rows).map_err(err);
    }
    let txt = rows
        .iter()
        .map(|r| {
            format!(
                "{}  {}  {}  {}  {}  {}",
                r.at, r.stage, r.id, r.source, r.destination, r.detail
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    match fmt {
        "html" => Ok(format!(
            "<!doctype html><meta charset=utf-8><title>RustClean</title><pre>{}</pre>",
            txt.replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;")
        )),
        "txt" => Ok(txt),
        _ => Err("可选格式 txt / json / html".into()),
    }
}
#[test]
fn journal() {
    let db = Store::at(Path::new(":memory:")).unwrap();
    db.log("1", "移动中", "<path>", "", "").unwrap();
    assert_eq!(db.read(true).unwrap().len(), 1);
    db.log("1", "恢复", "", "", "").unwrap();
    assert!(db.read(true).unwrap().is_empty());
    assert!(
        report(&db.read(false).unwrap(), "html")
            .unwrap()
            .contains("&lt;path&gt;")
    );
}
