use pinyin::ToPinyin;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Registration {
    pub id: String,
    pub name: String,
    pub digest: String,
}

#[derive(Clone, Default, Serialize, Deserialize, Debug, PartialEq, Eq)]
pub struct App {
    pub inferred: bool,
    pub id: String,
    pub name: String,
    pub publisher: String,
    pub version: String,
    pub date: String,
    pub size_kb: u64,
    pub location: Option<PathBuf>,
    pub command: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub missing_uninstaller: Option<PathBuf>,
    pub msi: bool,
    pub view: String,
    pub icon: String,
    #[serde(skip)]
    pub search_key: String,
}
impl App {
    pub fn index(&mut self) {
        let mut full = String::new();
        let mut initial = String::new();
        for c in self.name.as_str().to_pinyin().flatten() {
            full.push_str(c.plain());
            initial.push_str(&c.plain()[..1]);
        }
        self.search_key = format!(
            "{} {} {} {} {} {}",
            self.name,
            self.publisher,
            self.folder(),
            self.id,
            full,
            initial
        )
        .to_lowercase();
    }
    pub fn folder(&self) -> String {
        self.location
            .as_deref()
            .unwrap_or(Path::new(""))
            .display()
            .to_string()
    }
    pub fn matches(&self, q: &str) -> bool {
        let q = q.trim().to_lowercase();
        if self.search_key.contains(&q) {
            return true;
        }
        if q.len() < 3 || !q.is_ascii() {
            return false;
        }
        use nucleo_matcher::{Config, Matcher, Utf32Str};
        let mut buf = vec![];
        Matcher::new(Config::DEFAULT)
            .fuzzy_match(
                Utf32Str::new(&self.name.to_lowercase(), &mut buf),
                Utf32Str::Ascii(q.as_bytes()),
            )
            .is_some()
    }
    pub fn size(&self) -> String {
        if self.size_kb == 0 {
            "—".into()
        } else {
            human(self.size_kb * 1024)
        }
    }
    pub fn kind(&self) -> &str {
        if self.view.is_empty() {
            "Portable"
        } else if self.msi {
            "MSI"
        } else {
            "EXE"
        }
    }
    pub fn missing(&self) -> bool {
        self.location
            .as_ref()
            .is_some_and(|p| matches!(p.try_exists(), Ok(false)))
    }
}
pub fn human(n: u64) -> String {
    if n >= 1 << 30 {
        format!("{:.2} GB", n as f64 / 1073741824.)
    } else if n >= 1 << 20 {
        format!("{:.1} MB", n as f64 / 1048576.)
    } else {
        format!("{} KB", n.div_ceil(1024))
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Risk {
    Cache,
    Review,
    Protected,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegistryTarget {
    pub publisher: String,
    pub product: String,
    pub digest: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub registry: Option<RegistryTarget>,
    pub stamp: Option<(u64, u64, u64)>,
    pub path: PathBuf,
    pub risk: Risk,
    pub reason: String,
    pub bytes: u64,
}
pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
pub type Result<T> = std::result::Result<T, String>;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn find() {
        let mut a = App {
            name: "微信".into(),
            ..App::default()
        };
        a.index();
        assert!(a.matches("wx") && a.matches("weixin") && !a.matches("Word"));
    }
    #[test]
    fn units() {
        assert_eq!(human(1048576), "1.0 MB");
    }
}

/// Shared by the scanner and the GUI. Count work visited, not a guessed percentage.
#[derive(Default)]
pub struct Progress {
    cancelled: std::sync::atomic::AtomicBool,
    paused: std::sync::atomic::AtomicBool,
    count: std::sync::atomic::AtomicU64,
}
use std::sync::atomic::Ordering;
impl Progress {
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed)
    }
    pub fn toggle(&self) {
        self.paused.fetch_xor(true, Ordering::Relaxed);
    }
    pub fn paused(&self) -> bool {
        self.paused.load(Ordering::Relaxed)
    }
    pub fn count(&self) -> u64 {
        self.count.load(Ordering::Relaxed)
    }
    pub fn checkpoint(&self) -> bool {
        while self.paused() && !self.cancelled.load(Ordering::Relaxed) {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        self.count.fetch_add(1, Ordering::Relaxed);
        self.cancelled.load(Ordering::Relaxed)
    }
}
#[test]
fn cancellation_while_paused() {
    let p = Progress::default();
    assert!(!p.checkpoint());
    p.toggle();
    p.cancel();
    assert!(p.checkpoint());
}
