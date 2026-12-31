extern crate gpui_kit as gpui;
mod chrome;
mod icons;
mod results;
use gpui_kit::{
    component::{
        ActiveTheme, Theme, ThemeMode,
        button::{Button, ButtonVariants},
        h_flex,
        input::{Input, InputEvent, InputState},
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use rc_core::{App as Software, Item, Risk, human};
use rc_platform_windows as win;
use rc_storage::{Record, Store};
use rc_uninstaller as engine;
use results::{Row, Tree};
use std::{
    collections::BTreeSet,
    sync::{Arc, LazyLock},
};

static LOGO: LazyLock<Arc<Image>> = LazyLock::new(|| {
    Arc::new(Image::from_bytes(
        ImageFormat::Svg,
        include_bytes!("../../../assets/rustclean.svg").to_vec(),
    ))
});

// Bundle the app's icons and the controls used by GPUI's input and button components.
gpui_kit::assets::icon_assets!(
    AppAssets,
    [
        LayoutGrid,
        FolderOpen,
        ScanSearch,
        Archive,
        Clock,
        Settings,
        Package,
        Square,
        SquareCheck,
        Lock,
        ShieldCheck,
        WindowMinimize,
        WindowMaximize,
        WindowRestore,
        WindowClose,
        ChevronDown,
        ChevronLeft,
        ChevronRight,
        ChevronUp,
        Asterisk,
        CaseSensitive,
        Check,
        Close,
        Copy,
        Eye,
        EyeOff,
        File,
        Loader,
        Minus,
        Plus,
        Regex,
        Replace,
        Search,
        WholeWord,
    ]
);

const NAV: [(&str, &str, &str); 6] = [
    ("已安装软件", "Applications", "layout-grid"),
    ("强制卸载", "Force removal", "folder-open"),
    ("残留清理", "Leftovers", "scan-search"),
    ("隔离区", "Quarantine", "archive"),
    ("操作历史", "History", "clock"),
    ("设置", "Settings", "settings"),
];
type Cx<'a> = Context<'a, Desk>;
#[derive(Clone)]
enum Pending {
    AutoCleanup,
    Expired(Vec<Record>),
    Batch(Vec<Software>),
    Purge(String),
    Official(bool),
    Registration(rc_core::Registration),
    Move,
    Restore(String),
}
struct Desk {
    retention: u32,
    auto: bool,
    processes: Vec<win::process::Running>,
    selected: BTreeSet<usize>,
    batch: Vec<(Software, String, Vec<Item>)>,
    apps: Vec<Software>,
    icons: icons::Icons,
    visible: Vec<usize>,
    active: Option<Software>,
    input: Entity<InputState>,
    path: Entity<InputState>,
    page: usize,
    filter: usize,
    sort: usize,
    reverse: bool,
    results: Vec<Item>,
    tree: Tree,
    checked: BTreeSet<usize>,
    records: Vec<Record>,
    status: String,
    pending: Option<Pending>,
    busy: bool,
    cancel: Option<Arc<rc_core::Progress>>,
    english: bool,
}
impl Desk {
    fn tr(&self, zh: &'static str, en: &'static str) -> &'static str {
        if self.english { en } else { zh }
    }
    fn new(target: Option<String>, w: &mut Window, cx: &mut Cx) -> Self {
        let prefs = rc_storage::settings().unwrap_or_default();
        let english = prefs.language == "en";
        match prefs.theme.as_str() {
            "dark" => Theme::change(ThemeMode::Dark, Some(w), cx),
            "light" => Theme::change(ThemeMode::Light, Some(w), cx),
            _ => Theme::sync_system_appearance(Some(w), cx),
        }
        let input = cx.new(|cx| {
            InputState::new(w, cx).placeholder(if english {
                "Search apps, publishers, paths"
            } else {
                "搜索名称、拼音、发布者或路径"
            })
        });
        let path = cx.new(|cx| {
            InputState::new(w, cx).placeholder(if english {
                "App name or absolute path"
            } else {
                "输入软件名称或完整路径，也可拖入文件夹、EXE 或快捷方式"
            })
        });
        cx.subscribe(&input, |this, input, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.refilter(&input.read(cx).value());
                cx.notify()
            }
        })
        .detach();
        cx.subscribe(&path, |this, input, event, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.identify(input.read(cx).value().to_string(), cx)
            }
        })
        .detach();
        let mut this = Self {
            retention: prefs.retention_days,
            auto: prefs.auto_purge_since.is_some(),
            processes: vec![],
            selected: BTreeSet::new(),
            batch: Vec::new(),
            apps: vec![],
            icons: icons::Icons::default(),
            visible: vec![],
            active: None,
            input,
            path,
            page: 0,
            filter: 0,
            sort: 0,
            reverse: false,
            results: vec![],
            tree: Tree::default(),
            checked: BTreeSet::new(),
            records: vec![],
            status: String::new(),
            pending: None,
            busy: false,
            cancel: None,
            english,
        };
        if this.auto {
            this.task(
                "正在核对到期备份…",
                move || {
                    Ok(Store::open()
                        .and_then(|db| rc_quarantine::automatic(&db, &prefs, rc_core::now()))
                        .unwrap_or_else(|e| Some(format!("未完成到期检查 · {e}"))))
                },
                move |s, result, cx| s.load_with_status(target, result.unwrap_or_default(), cx),
                cx,
            )
        } else {
            this.load(target, cx)
        }
        this
    }
    fn task<T: Send + 'static>(
        &mut self,
        label: &str,
        job: impl FnOnce() -> rc_core::Result<T> + Send + 'static,
        done: impl FnOnce(&mut Self, T, &mut Cx) + 'static,
        cx: &mut Cx,
    ) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.status = label.into();
        self.pending = None;
        cx.notify();
        let job = cx.background_executor().spawn(async move { job() });
        cx.spawn(async move |this, cx| {
            let r = job.await;
            let _ = this.update(cx, |s, cx| {
                s.busy = false;
                s.cancel = None;
                s.status.clear();
                match r {
                    Ok(value) => done(s, value, cx),
                    Err(e) => s.status = e,
                }
                cx.notify()
            });
        })
        .detach();
    }
    fn load(&mut self, target: Option<String>, cx: &mut Cx) {
        self.load_with_status(target, String::new(), cx)
    }
    fn replace_apps(&mut self, apps: Vec<Software>, cx: &mut Cx) {
        self.icons.clear(cx);
        self.apps = apps;
        self.selected.clear();
        self.refilter(&self.input.read(cx).value());
    }
    fn load_with_status(&mut self, target: Option<String>, message: String, cx: &mut Cx) {
        self.task(
            "读取安装记录…",
            || Ok(win::list()),
            move |s, apps, cx| {
                s.status = message;
                s.replace_apps(apps, cx);
                s.active = None;
                if let Some(q) = target {
                    let verb = std::env::args_os().nth(2).unwrap_or_default();
                    if verb == "info" || verb == "uninstall" {
                        match win::resolve(&s.apps, &q) {
                            Ok(a) if a.id.is_empty() && verb == "uninstall" => {
                                s.active = Some(a);
                                s.scan(cx)
                            }
                            Ok(a) => {
                                s.active = Some(a.clone());
                                if verb == "uninstall" {
                                    match engine::preview(&a) {
                                        Ok(_) => s.prepare(Pending::Official(true), cx),
                                        Err(e) => s.status = e,
                                    }
                                }
                            }
                            Err(e) => s.status = e,
                        }
                        return;
                    }
                    s.page = 1;
                    s.identify(q, cx)
                }
            },
            cx,
        );
    }
    fn refilter(&mut self, q: &str) {
        self.visible = self
            .apps
            .iter()
            .enumerate()
            .filter(|(_, a)| {
                a.matches(q)
                    && match self.filter {
                        1 => a.size_kb >= 1024 * 1024,
                        2 => a.command.is_empty(),
                        3 => a.missing() || a.missing_uninstaller.is_some(),
                        4 => a.missing_uninstaller.is_some(),
                        _ => true,
                    }
            })
            .map(|(i, _)| i)
            .collect();
        self.visible.sort_by(|i, j| {
            let (a, b) = (&self.apps[*i], &self.apps[*j]);
            match self.sort {
                1 => b.size_kb.cmp(&a.size_kb),
                2 => b.date.cmp(&a.date),
                3 => a.publisher.cmp(&b.publisher),
                _ => i.cmp(j),
            }
        });
        if self.reverse {
            self.visible.reverse()
        }
    }
    fn navigate(&mut self, n: usize, cx: &mut Cx) {
        if self.busy {
            return;
        }
        self.page = n;
        self.selected.clear();
        self.status.clear();
        self.pending = None;
        self.results.clear();
        self.tree.reset(&[]);
        self.checked.clear();
        self.active = None;
        if n == 3 || n == 4 {
            self.task(
                "读取记录…",
                move || Store::open()?.read(n == 3),
                |s, rows, _| s.records = rows,
                cx,
            )
        }
        cx.notify()
    }
    fn identify(&mut self, q: String, cx: &mut Cx) {
        if self.busy {
            return;
        }
        self.pending = None;
        match engine::identify(&q, &self.apps, self.page == 2) {
            Ok(a) => {
                self.active = Some(a);
                self.scan(cx)
            }
            Err(e) => self.status = e,
        }
        cx.notify()
    }
    fn scan(&mut self, cx: &mut Cx) {
        self.scan_roots(vec![], cx)
    }
    fn scan_roots(&mut self, roots: Vec<std::path::PathBuf>, cx: &mut Cx) {
        if self.busy {
            return;
        }
        let Some(a) = self.active.clone() else { return };
        self.page = 2;
        self.results.clear();
        self.tree.reset(&[]);
        self.checked.clear();
        let cancel = Arc::new(rc_core::Progress::default());
        self.cancel = Some(cancel.clone());
        let ticker = cancel.clone();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(180))
                    .await;
                if this
                    .update(cx, |s, cx| {
                        let active = s.cancel.as_ref().is_some_and(|c| Arc::ptr_eq(c, &ticker));
                        if active {
                            cx.notify()
                        }
                        active
                    })
                    .ok()
                    != Some(true)
                {
                    break;
                }
            }
        })
        .detach();
        let apps = self.apps.clone();
        let removed = a.missing_uninstaller.is_some() && !apps.iter().any(|b| b.id == a.id);
        self.task(
            "正在扫描关联目录…",
            move || {
                let rows = engine::discover(&a, &apps, &roots, &cancel);
                if cancel.checkpoint() {
                    Err("已取消扫描".into())
                } else {
                    Ok(rows)
                }
            },
            move |s, rows, _| {
                s.results = rows;
                s.tree.reset(&s.results);
                s.status = format!(
                    "{}找到 {} 项 · 请逐项核对，隔离不会释放磁盘空间",
                    if removed {
                        "安装记录已移入隔离区 · "
                    } else {
                        ""
                    },
                    s.results.len()
                );
            },
            cx,
        )
    }
    fn pick(&mut self, files: bool, cx: &mut Cx) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files,
            directories: !files,
            multiple: false,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = receiver.await
                && let Some(path) = paths.first()
            {
                let _ = this.update(cx, |s, cx| s.identify(path.display().to_string(), cx));
            }
        })
        .detach()
    }
    fn prepare(&mut self, action: Pending, cx: &mut Cx) {
        if self.busy {
            return;
        }
        let paths: Vec<_> = match &action {
            Pending::Batch(apps) => apps.iter().filter_map(|a| a.location.clone()).collect(),
            Pending::Official(_) => self
                .active
                .iter()
                .filter_map(|a| a.location.clone())
                .collect(),
            Pending::Move => self
                .checked
                .iter()
                .map(|&i| self.results[i].path.clone())
                .collect(),
            _ => vec![],
        };
        self.task(
            "检查正在运行的程序…",
            move || win::process::running(&paths),
            move |s, rows, _| {
                s.processes = rows;
                s.pending = Some(action);
            },
            cx,
        )
    }
    fn registration_button(&self, cx: &Cx) -> Button {
        Button::new("remove-registration")
            .label(self.tr("移除失效记录", "Remove broken entry"))
            .on_click(cx.listener(|s, _, _, cx| {
                let Some(a) = s.active.clone() else { return };
                s.task(
                    "核对卸载记录…",
                    move || {
                        if !win::list().contains(&a) {
                            return Err("安装信息已变化，请刷新".into());
                        }
                        win::registration::preview(&a)
                    },
                    |s, snapshot, _| s.pending = Some(Pending::Registration(snapshot)),
                    cx,
                );
            }))
    }
    fn execute(&mut self, cx: &mut Cx) {
        if self.busy {
            return;
        }
        match self.pending.take() {
            Some(Pending::Registration(snapshot)) => {
                let Some(a) = self.active.clone() else { return };
                self.task(
                    "备份并移除失效安装记录…",
                    move || {
                        rc_quarantine::remove_registration(&Store::open()?, &a, &snapshot)?;
                        Ok((a, win::list()))
                    },
                    |s, (a, apps), cx| {
                        s.replace_apps(apps, cx);
                        s.active = Some(a);
                        s.batch.clear();
                        s.scan(cx);
                    },
                    cx,
                )
            }
            Some(Pending::AutoCleanup) => self.set_retention(self.retention, true, cx),
            Some(Pending::Expired(rows)) => {
                let days = self.retention;
                self.task(
                    "正在校验并清理到期备份…",
                    move || {
                        let db = Store::open()?;
                        if rc_storage::settings()?.retention_days != days {
                            return Err("保留期限已改变，请刷新".into());
                        }
                        let msg = rc_quarantine::purge_batch(&db, &rows, days, rc_core::now())?;
                        Ok((msg, db.read(true)?))
                    },
                    |s, (msg, rows), _| {
                        s.records = rows;
                        s.status = msg
                    },
                    cx,
                )
            }
            Some(Pending::Batch(targets)) => self.task(
                "依次等待各官方卸载器退出，完成后扫描残留…",
                move || {
                    let mut summary = vec![];
                    for a in targets {
                        let result = engine::official(&a);
                        let items = if result.is_ok() {
                            engine::discover(&a, &win::list(), &[], &rc_core::Progress::default())
                        } else {
                            vec![]
                        };
                        let stop = result.is_err();
                        summary.push((a, result.unwrap_or_else(|e| e), items));
                        if stop {
                            break;
                        }
                    }
                    Ok((win::list(), summary))
                },
                |s, (apps, summary), cx| {
                    s.replace_apps(apps, cx);
                    s.active = None;
                    s.batch = summary;
                    s.page = 2;
                    s.results.clear();
                    s.tree.reset(&[]);
                    s.checked.clear();
                    s.status = "遇到未完成的卸载会停止队列。选择报告中的软件查看残留。".into();
                },
                cx,
            ),
            Some(Pending::Official(deep)) => {
                let Some(a) = self.active.clone() else { return };
                self.task(
                    "等待官方卸载程序…",
                    move || {
                        let msg = engine::official(&a)?;
                        Ok((msg, a, win::list()))
                    },
                    move |s, (msg, a, apps), cx| {
                        s.replace_apps(apps, cx);
                        s.pending = None;
                        s.active = Some(a);
                        s.status = msg;
                        if deep {
                            s.scan(cx)
                        } else {
                            s.active = None;
                            s.page = 0;
                        }
                    },
                    cx,
                )
            }
            Some(Pending::Move) => {
                let Some(a) = self.active.clone() else { return };
                let items: Vec<_> = self
                    .checked
                    .iter()
                    .map(|&i| self.results[i].clone())
                    .collect();
                self.task(
                    "正在隔离…",
                    move || engine::quarantine(&a, &items),
                    |s, _, cx| s.navigate(3, cx),
                    cx,
                )
            }
            Some(Pending::Purge(id)) => self.task(
                "正在清空隔离备份…",
                move || rc_quarantine::purge(&Store::open()?, &id),
                |s, _, cx| s.navigate(3, cx),
                cx,
            ),
            Some(Pending::Restore(id)) => self.task(
                "正在恢复…",
                move || {
                    rc_quarantine::restore(&Store::open()?, &id)?;
                    Ok(win::list())
                },
                |s, apps, cx| {
                    s.replace_apps(apps, cx);
                    s.navigate(3, cx)
                },
                cx,
            ),
            None => {}
        }
    }
    fn row(&mut self, i: usize, window: &mut Window, cx: &mut Cx) -> Stateful<Div> {
        let a = &self.apps[self.visible[i]];
        let icon = self.icons.show(a, window, cx);
        let t = cx.theme();
        let idx = self.visible[i];
        let selected = self.active.as_ref().is_some_and(|b| a.id == b.id);
        let hover = t.muted;
        let mut r = h_flex()
            .id(("app", i))
            .w_full()
            .h(px(58.))
            .px_3()
            .gap_3()
            .border_b_1()
            .border_color(t.border)
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .when(selected, |s| s.bg(hover))
            .child(
                div()
                    .id(("select", i))
                    .cursor_pointer()
                    .child(ico(if self.selected.contains(&idx) {
                        "square-check"
                    } else {
                        "square"
                    }))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        cx.stop_propagation();
                        if s.busy {
                            return;
                        }
                        if !s.selected.remove(&idx) {
                            s.selected.insert(idx);
                        }
                        s.active = None;
                        cx.notify()
                    })),
            )
            .child(icon)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .child(
                        div()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .child(a.name.clone()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .truncate()
                            .text_color(t.muted_foreground)
                            .child(if a.missing_uninstaller.is_some() {
                                format!(
                                    "{}  {}",
                                    self.tr("卸载器缺失", "Missing uninstaller"),
                                    a.publisher
                                )
                            } else {
                                a.publisher.clone()
                            }),
                    ),
            )
            .on_click(cx.listener(move |s, _, _, cx| {
                if !s.busy {
                    s.active = Some(s.apps[idx].clone());
                    s.pending = None;
                    s.status.clear();
                    cx.notify()
                }
            }));
        if self.active.is_none() {
            r = r
                .child(cell(a.version.clone(), 112.))
                .child(cell(a.date.clone(), 90.))
        }
        r.child(cell(a.size(), 76.)).child(ico("chevron-right"))
    }
    fn software(&mut self, window: &mut Window, cx: &mut Cx) -> AnyElement {
        let t = cx.theme();
        let line = t.border;
        let muted = t.muted_foreground;
        let mut filters = h_flex().gap_1();
        for (i, (z, e)) in [
            ("全部", "All"),
            ("大于 1 GB", "Large"),
            ("无卸载命令", "No command"),
            ("路径失效", "Missing"),
            ("卸载器缺失", "Missing uninstaller"),
        ]
        .into_iter()
        .enumerate()
        {
            filters = filters.child(
                Button::new(("filter", i))
                    .label(self.tr(z, e))
                    .ghost()
                    .when(self.filter == i, |b| b.primary())
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.filter = i;
                        s.active = None;
                        s.refilter(&s.input.read(cx).value());
                        cx.notify()
                    })),
            )
        }
        let mut header = h_flex()
            .h(px(36.))
            .px_3()
            .gap_3()
            .bg(t.muted)
            .text_color(muted)
            .text_xs()
            .child(
                div()
                    .flex_1()
                    .child(self.tr("软件名称 / 发布者", "Application / Publisher")),
            );
        if self.active.is_none() {
            header = header
                .child(cell(self.tr("版本", "Version").into(), 112.))
                .child(cell(self.tr("安装日期", "Installed").into(), 90.))
        }
        header = header.child(cell(self.tr("估算大小", "Size").into(), 104.));
        let mut table = v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .border_1()
            .rounded_lg()
            .border_color(line)
            .overflow_hidden()
            .child(header);
        if self.visible.is_empty() {
            table = table.child(div().p_6().text_color(muted).child(if self.busy {
                "…"
            } else {
                self.tr("没有匹配的软件", "No matching applications")
            }))
        } else {
            table = table.child(
                uniform_list(
                    "applications",
                    self.visible.len(),
                    cx.processor(|s, range: std::ops::Range<usize>, window, cx| {
                        range.map(|i| s.row(i, window, cx)).collect()
                    }),
                )
                .flex_1(),
            )
        }
        let mut body = h_flex()
            .gap_3()
            .flex_1()
            .min_h_0()
            .items_start()
            .child(table);
        if let Some(a) = &self.active {
            let mut details = v_flex()
                .id("details")
                .w(px(295.))
                .h_full()
                .overflow_y_scroll()
                .border_1()
                .border_color(line)
                .rounded_lg()
                .p_4()
                .gap_3()
                .child(
                    h_flex()
                        .justify_between()
                        .child(self.tr("软件详情", "Details"))
                        .child(
                            Button::new("close")
                                .ghost()
                                .label("×")
                                .on_click(cx.listener(|s, _, _, cx| {
                                    s.active = None;
                                    s.pending = None;
                                    cx.notify()
                                })),
                        ),
                )
                .child(
                    h_flex()
                        .gap_2()
                        .child(self.icons.show(a, window, cx))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_lg()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(a.name.clone()),
                        ),
                )
                .child(a.publisher.clone())
                .child(format!(
                    "{}   ·   {}   ·   {}",
                    a.kind(),
                    a.version,
                    a.size()
                ));
            if a.missing_uninstaller.is_some() {
                details = details.child(
                    v_flex().gap_2().p_3().rounded_md().border_1().border_color(line)
                        .child(div().font_weight(FontWeight::SEMIBOLD)
                            .child(self.tr("找不到卸载程序", "Uninstaller missing")))
                        .child(div().text_xs().text_color(muted).child(self.tr(
                            "若软件已卸载，可备份并移除列表记录。若仍在使用，请先修复安装。",
                            "Remove the entry only if the app is gone. Otherwise repair the installation.",
                        )))
                        .child(self.registration_button(cx))
                );
            }
            for (label, val) in [
                (
                    if a.inferred {
                        "推测位置，请核对"
                    } else {
                        "安装位置"
                    },
                    a.folder(),
                ),
                ("卸载命令", a.command.clone()),
                ("注册表", win::registry_path(a)),
            ] {
                details = details
                    .child(div().text_xs().text_color(muted).child(label))
                    .child(div().text_xs().child(if val.is_empty() {
                        "—".into()
                    } else {
                        val.clone()
                    }))
                    .child(
                        Button::new(label)
                            .ghost()
                            .label(self.tr("复制", "Copy"))
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(val.clone()))
                            })),
                    )
            }
            if let Some(p) = a.location.clone() {
                details = details.child(
                    Button::new("folder")
                        .label(self.tr("打开目录", "Open folder"))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            if let Err(e) = engine::open_folder(&p) {
                                s.status = e
                            }
                            cx.notify()
                        })),
                )
            }
            details = details.child(
                Button::new("scan")
                    .label(self.tr("扫描关联文件", "Scan files"))
                    .on_click(cx.listener(|s, _, _, cx| s.scan(cx))),
            );
            for (deep, label) in [
                (true, self.tr("深度卸载", "Deep uninstall")),
                (false, self.tr("标准卸载", "Standard uninstall")),
            ]
            .into_iter()
            .filter(|_| a.missing_uninstaller.is_none())
            {
                details = details.child(
                    Button::new(label)
                        .when(deep, |b| b.primary())
                        .label(label)
                        .on_click(cx.listener(move |s, _, _, cx| {
                            if let Some(a) = &s.active {
                                match engine::preview(a) {
                                    Ok(_) => s.prepare(Pending::Official(deep), cx),
                                    Err(e) => s.status = e,
                                }
                                cx.notify()
                            }
                        })),
                )
            }
            body = body.child(details)
        }
        v_flex()
            .size_full()
            .gap_3()
            .child(
                h_flex()
                    .gap_2()
                    .child(div().flex_1().child(Input::new(&self.input)))
                    .when(!self.selected.is_empty(), |v| {
                        v.child(
                            Button::new("batch")
                                .primary()
                                .label(format!(
                                    "{} ({})",
                                    self.tr("批量卸载", "Batch uninstall"),
                                    self.selected.len()
                                ))
                                .on_click(cx.listener(|s, _, _, cx| {
                                    if s.busy {
                                        return;
                                    }
                                    let targets: Vec<_> =
                                        s.selected.iter().map(|i| s.apps[*i].clone()).collect();
                                    for a in &targets {
                                        if let Err(e) = engine::preview(a) {
                                            s.status = format!("{} · {}", a.name, e);
                                            cx.notify();
                                            return;
                                        }
                                    }
                                    s.prepare(Pending::Batch(targets), cx);
                                    cx.notify()
                                })),
                        )
                    })
                    .child(
                        Button::new("refresh")
                            .label(self.tr("刷新", "Refresh"))
                            .on_click(cx.listener(|s, _, _, cx| s.load(None, cx))),
                    ),
            )
            .child(
                h_flex().justify_between().child(filters).child(
                    Button::new("sort")
                        .ghost()
                        .label(format!(
                            "{}  ↓",
                            if self.english {
                                ["Name", "Size", "Date", "Vendor"][self.sort]
                            } else {
                                ["名称", "大小", "日期", "发布者"][self.sort]
                            }
                        ))
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.sort = (s.sort + 1) % 4;
                            s.refilter(&s.input.read(cx).value());
                            cx.notify()
                        })),
                ),
            )
            .child(body)
            .into_any_element()
    }

    fn set_retention(&mut self, days: u32, auto: bool, cx: &mut Cx) {
        self.status = rc_storage::settings()
            .and_then(|mut p| {
                p.retention_days = days;
                p.auto_purge_since = if auto {
                    Some(p.auto_purge_since.unwrap_or_else(rc_core::now))
                } else {
                    None
                };
                rc_storage::save(&p)
            })
            .map_or_else(
                |e| e,
                |_| {
                    self.retention = days;
                    self.auto = auto;
                    "隔离区设置已保存".into()
                },
            );
        cx.notify()
    }
    fn other(&self, cx: &mut Cx) -> AnyElement {
        let t = cx.theme();
        let border = t.border;
        let muted = t.muted_foreground;
        let mut panel = v_flex().size_full().gap_3();
        if self.page == 2 && !self.batch.is_empty() {
            let mut summary = v_flex()
                .id("summary")
                .max_h(px(152.))
                .overflow_y_scroll()
                .gap_1();
            for (i, (a, msg, items)) in self.batch.iter().enumerate() {
                summary = summary.child(
                    Button::new(("summary", i))
                        .ghost()
                        .label(format!("{}   ·   {}   ·   {} 项", a.name, msg, items.len()))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            if s.busy {
                                return;
                            }
                            let (a, _, items) = &s.batch[i];
                            s.active = Some(a.clone());
                            s.results = items.clone();
                            s.tree.reset(&s.results);
                            s.checked.clear();
                            cx.notify()
                        })),
                )
            }
            panel = panel.child(summary)
        }
        if self.page == 1 || self.page == 2 {
            panel = panel
                .child(
                    h_flex()
                        .gap_2()
                        .child(div().flex_1().child(Input::new(&self.path)))
                        .child(
                            Button::new("lookup")
                                .primary()
                                .label(self.tr("扫描", "Scan"))
                                .on_click(cx.listener(|s, _, _, cx| {
                                    s.identify(s.path.read(cx).value().to_string(), cx)
                                })),
                        ),
                )
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            Button::new("choose-dir")
                                .label(self.tr("选择安装目录", "Select folder"))
                                .on_click(cx.listener(|s, _, _, cx| s.pick(false, cx))),
                        )
                        .child(
                            Button::new("choose-file")
                                .label(self.tr("选择程序或快捷方式", "Select EXE or shortcut"))
                                .on_click(cx.listener(|s, _, _, cx| s.pick(true, cx))),
                        )
                        .when(self.active.is_some(), |v| {
                            v.child(
                                Button::new("deep-scan")
                                    .label(
                                        self.tr("指定磁盘或目录深度扫描", "Scan drives or folders"),
                                    )
                                    .on_click(cx.listener(|s, _, _, cx| {
                                        if s.busy {
                                            return;
                                        }
                                        let dialog = cx.prompt_for_paths(PathPromptOptions {
                                            files: false,
                                            directories: true,
                                            multiple: true,
                                            prompt: Some("选择扫描范围".into()),
                                        });
                                        cx.spawn(async move |this, cx| {
                                            if let Ok(Ok(Some(roots))) = dialog.await
                                                && !roots.is_empty()
                                            {
                                                let _ = this
                                                    .update(cx, |s, cx| s.scan_roots(roots, cx));
                                            }
                                        })
                                        .detach();
                                    })),
                            )
                        }),
                );
            if let Some(a) = &self.active {
                panel = panel.child(
                    h_flex()
                        .justify_between()
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .flex_1()
                                .truncate()
                                .child(a.name.clone()),
                        )
                        .when(
                            !self.busy
                                && !a.id.is_empty()
                                && self.apps.iter().any(|b| a.id == b.id),
                            |v| {
                                if a.missing_uninstaller.is_some() {
                                    return v.child(self.registration_button(cx));
                                }
                                v.child(
                                    Button::new("official-here")
                                        .primary()
                                        .label(
                                            self.tr("运行官方卸载程序", "Run vendor uninstaller"),
                                        )
                                        .on_click(cx.listener(|s, _, _, cx| {
                                            if let Some(a) = &s.active {
                                                match engine::preview(a) {
                                                    Ok(_) => s.prepare(Pending::Official(true), cx),
                                                    Err(e) => s.status = e,
                                                }
                                                cx.notify()
                                            }
                                        })),
                                )
                            },
                        )
                        .gap_2()
                        .child(
                            Button::new("isolate")
                                .label(format!(
                                    "{} ({})",
                                    self.tr("隔离所选", "Quarantine"),
                                    self.checked.len()
                                ))
                                .on_click(cx.listener(|s, _, _, cx| {
                                    if !s.checked.is_empty() {
                                        s.prepare(Pending::Move, cx)
                                    }
                                    cx.notify()
                                })),
                        ),
                );
                let list = uniform_list(
                    "results",
                    self.tree.rows.len(),
                    cx.processor(move |s, range: std::ops::Range<usize>, _, cx| {
                        range
                            .map(|index| {
                                let i = match s.tree.rows[index] {
                                    Row::Item(i) => i,
                                    Row::Header(group, count) => {
                                        let selected = s.tree.selected(group, &s.checked);
                                        return h_flex()
                                            .id(("result-group", group as usize))
                                            .h(px(65.))
                                            .w_full()
                                            .px_3()
                                            .gap_2()
                                            .cursor_pointer()
                                            .border_b_1()
                                            .border_color(border)
                                            .child(ico(if s.tree.collapsed(group) {
                                                "chevron-right"
                                            } else {
                                                "chevron-down"
                                            }))
                                            .child(
                                                div()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .child(group.title(s.english)),
                                            )
                                            .child(
                                                div()
                                                    .px_2()
                                                    .rounded_full()
                                                    .bg(cx.theme().muted)
                                                    .text_xs()
                                                    .child(count.to_string()),
                                            )
                                            .when(selected > 0, |v| {
                                                v.child(div().text_xs().text_color(muted).child(
                                                    format!(
                                                        "{} {selected}",
                                                        s.tr("已选", "Selected")
                                                    ),
                                                ))
                                            })
                                            .on_click(cx.listener(move |s, _, _, cx| {
                                                s.tree.toggle(group);
                                                cx.notify()
                                            }));
                                    }
                                };
                                let r = &s.results[i];
                                let allowed = r.risk != Risk::Protected;
                                let mark = if !allowed {
                                    "lock"
                                } else if s.checked.contains(&i) {
                                    "square-check"
                                } else {
                                    "square"
                                };
                                h_flex()
                                    .id(("result", i))
                                    .pl_8()
                                    .w_full()
                                    .h(px(65.))
                                    .pr_3()
                                    .gap_3()
                                    .border_b_1()
                                    .border_color(border)
                                    .cursor_pointer()
                                    .child(ico(mark))
                                    .child(
                                        v_flex()
                                            .flex_1()
                                            .min_w_0()
                                            .child(
                                                div()
                                                    .truncate()
                                                    .child(r.path.display().to_string()),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(muted)
                                                    .child(r.reason.clone()),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .bg(cx.theme().muted)
                                            .rounded_md()
                                            .px_2()
                                            .py_1()
                                            .child(match r.risk {
                                                Risk::Protected => s.tr("仅查看", "Read only"),
                                                Risk::Review => s.tr("需核对", "Review"),
                                                Risk::Cache => s.tr("缓存", "Cache"),
                                            }),
                                    )
                                    .child(if r.stamp.is_some() || r.registry.is_some() {
                                        human(r.bytes)
                                    } else {
                                        "—".into()
                                    })
                                    .child(
                                        Button::new(("copy-item", i))
                                            .ghost()
                                            .label(s.tr("复制", "Copy"))
                                            .on_click(cx.listener(move |s, _, _, cx| {
                                                cx.stop_propagation();
                                                cx.write_to_clipboard(ClipboardItem::new_string(
                                                    s.results[i].path.display().to_string(),
                                                ));
                                                s.status =
                                                    s.tr("已复制完整路径", "Path copied").into();
                                                cx.notify()
                                            })),
                                    )
                                    .on_click(cx.listener(move |s, _, _, cx| {
                                        if !s.busy && allowed {
                                            if !s.checked.remove(&i) {
                                                s.checked.insert(i);
                                            }
                                            s.pending = None;
                                            cx.notify()
                                        }
                                    }))
                            })
                            .collect()
                    }),
                )
                .flex_1();
                panel = panel.child(list)
            } else {
                panel = panel.child(
                    v_flex()
                        .flex_1()
                        .items_center()
                        .justify_center()
                        .gap_3()
                        .border_1()
                        .border_color(border)
                        .rounded_lg()
                        .child(ico("folder-open"))
                        .child(self.tr(
                            "拖入安装目录、程序或快捷方式",
                            "Drop a folder, program or shortcut",
                        ))
                        .child(div().text_color(muted).child(self.tr(
                            "先检查关联文件，再手动选择需要隔离的项目。",
                            "Review related files before selecting items to move.",
                        ))),
                )
            }
        } else if self.page == 3 || self.page == 4 {
            if self.page == 3 {
                let now = rc_core::now();
                let count = self
                    .records
                    .iter()
                    .filter(|r| r.expired(self.retention, now))
                    .count();
                let bytes = self
                    .records
                    .iter()
                    .filter_map(|r| r.receipt().ok())
                    .map(|v| v.bytes)
                    .sum::<u64>();
                panel = panel.child(
                    h_flex()
                        .justify_between()
                        .child(format!(
                            "{} 项  ·  {}  ·  保留 {} 天  ·  {} 项到期",
                            self.records.len(),
                            human(bytes),
                            self.retention,
                            count
                        ))
                        .when(count > 0, |v| {
                            v.child(
                                Button::new("expired")
                                    .label(self.tr("查看到期备份", "Review expired"))
                                    .on_click(cx.listener(|s, _, _, cx| {
                                        s.pending = Some(Pending::Expired(rc_quarantine::due(
                                            &s.records,
                                            s.retention,
                                            rc_core::now(),
                                        )));
                                        cx.notify()
                                    })),
                            )
                        }),
                );
            }
            if self.records.is_empty() {
                panel = panel.child(
                    div()
                        .text_color(muted)
                        .child(self.tr("暂无记录", "No records")),
                )
            } else {
                panel = panel.child(
                    uniform_list(
                        "records",
                        self.records.len(),
                        cx.processor(move |s, range: std::ops::Range<usize>, _, cx| {
                            range
                                .map(|i| {
                                    let r = &s.records[i];
                                    let id = r.id.clone();
                                    let purge_id = id.clone();
                                    h_flex()
                                        .h(px(72.))
                                        .border_b_1()
                                        .border_color(border)
                                        .gap_3()
                                        .child(r.stage.clone())
                                        .child(
                                            v_flex()
                                                .flex_1()
                                                .min_w_0()
                                                .child(div().truncate().child(r.source.clone()))
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .text_color(muted)
                                                        .truncate()
                                                        .child(r.summary(rc_core::now())),
                                                ),
                                        )
                                        .when(
                                            s.page == 3
                                                && matches!(
                                                    r.stage.as_str(),
                                                    "隔离" | "注册表隔离" | "安装记录隔离"
                                                ),
                                            |v| {
                                                v.child(
                                                    Button::new(("purge", i))
                                                        .ghost()
                                                        .label(
                                                            s.tr("永久删除", "Delete permanently"),
                                                        )
                                                        .on_click(cx.listener(
                                                            move |s, _, _, cx| {
                                                                s.pending = Some(Pending::Purge(
                                                                    purge_id.clone(),
                                                                ));
                                                                cx.notify()
                                                            },
                                                        )),
                                                )
                                            },
                                        )
                                        .when(s.page == 3, |v| {
                                            v.child(
                                                Button::new(("restore", i))
                                                    .label(s.tr("恢复", "Restore"))
                                                    .on_click(cx.listener(move |s, _, _, cx| {
                                                        s.pending =
                                                            Some(Pending::Restore(id.clone()));
                                                        cx.notify()
                                                    })),
                                            )
                                        })
                                })
                                .collect()
                        }),
                    )
                    .flex_1(),
                )
            }
        } else {
            panel = panel.child(self.tr("外观", "Appearance"));
            let mut themes = h_flex().gap_2();
            for (k, z, e) in [
                ("system", "跟随系统", "System"),
                ("light", "浅色", "Light"),
                ("dark", "深色", "Dark"),
            ] {
                themes = themes.child(Button::new(k).label(self.tr(z, e)).on_click(cx.listener(
                    move |s, _, w, cx| {
                        match k {
                            "light" => Theme::change(ThemeMode::Light, Some(w), cx),
                            "dark" => Theme::change(ThemeMode::Dark, Some(w), cx),
                            _ => Theme::sync_system_appearance(Some(w), cx),
                        }
                        s.status = rc_storage::settings()
                            .and_then(|mut p| {
                                p.theme = k.into();
                                rc_storage::save(&p)
                            })
                            .err()
                            .unwrap_or_default();
                        cx.notify()
                    },
                )))
            }
            panel = panel
                .child(themes)
                .child(div().mt_3().child(self.tr("隔离区保留期限","Quarantine retention")))
                .child(h_flex().gap_2().children([7,30,60,90].into_iter().map(|d|{
                    Button::new(("keep",d as usize)).when(d==self.retention,|b|b.primary()).label(format!("{d} 天")).on_click(cx.listener(move|s,_,_,cx|s.set_retention(d,s.auto,cx)))
                })).child(Button::new("auto-purge").label(if self.auto{"关闭到期自动清理"}else{"启用到期自动清理…"}).on_click(cx.listener(|s,_,_,cx|{
                    if s.auto{s.set_retention(s.retention,false,cx)}else{s.pending=Some(Pending::AutoCleanup);cx.notify()}
                }))))
                .child(
                    h_flex()
                        .gap_2()
                        .child(self.tr("其他用户同名目录（只读）", "Other profiles (read only)"))
                        .children([false, true].into_iter().map(|enabled| {
                            Button::new(if enabled {
                                "profiles-on"
                            } else {
                                "profiles-off"
                            })
                            .label(if enabled {
                                self.tr("启用", "Enable")
                            } else {
                                self.tr("关闭", "Disable")
                            })
                            .on_click(cx.listener(
                                move |s, _, _, cx| {
                                    s.status = rc_storage::settings()
                                        .and_then(|mut p| {
                                            p.other_users = enabled;
                                            rc_storage::save(&p)
                                        })
                                        .map_or_else(
                                            |e| e,
                                            |_| {
                                                if enabled {
                                                    "已启用其他用户同名目录检查".into()
                                                } else {
                                                    "已关闭其他用户检查".into()
                                                }
                                            },
                                        );
                                    cx.notify()
                                },
                            ))
                        })),
                )
                .child(
                    div()
                        .mt_3()
                        .child(self.tr("资源管理器右键菜单（当前用户）", "Explorer context menu")),
                )
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            Button::new("menu-on")
                                .label(self.tr("启用菜单", "Enable"))
                                .on_click(cx.listener(|s, _, _, cx| {
                                    s.status = win::context_menu(true).map_or_else(
                                        |e| e,
                                        |_| "已启用右键菜单，移动 EXE 前请先关闭菜单".into(),
                                    );
                                    cx.notify()
                                })),
                        )
                        .child(
                            Button::new("menu-off")
                                .label(self.tr("关闭菜单", "Disable"))
                                .on_click(cx.listener(|s, _, _, cx| {
                                    s.status = win::context_menu(false)
                                        .map_or_else(|e| e, |_| "已关闭右键菜单".into());
                                    cx.notify()
                                })),
                        ),
                )
                .child(
                    Button::new("lang")
                        .label("简体中文 / English")
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.english = !s.english;
                            s.status = rc_storage::settings()
                                .and_then(|mut p| {
                                    p.language = if s.english { "en" } else { "zh-CN" }.into();
                                    rc_storage::save(&p)
                                })
                                .err()
                                .unwrap_or_default();
                            cx.notify()
                        })),
                )
                .child(
                    div().text_color(muted).child(
                        rc_storage::home()
                            .map(|p| p.display().to_string())
                            .unwrap_or_default(),
                    ),
                )
                .child(self.tr(
                    "自动清理只处理启用后新增且通过校验的到期备份。官方卸载操作无法通过隔离区撤销。",
                    "Automatic cleanup only applies to verified backups created after enabling it.",
                ))
        }
        panel.into_any_element()
    }
}
fn cell(s: String, width: f32) -> Div {
    div().w(px(width)).text_xs().truncate().child(s)
}
fn ico(name: &str) -> impl IntoElement {
    gpui_kit::component::Icon::default()
        .path(format!("icons/{name}.svg"))
        .size(px(16.))
}
impl Render for Desk {
    fn render(&mut self, window: &mut Window, cx: &mut Cx) -> impl IntoElement {
        let t = cx.theme();
        let (bg, fg, muted, line, hover) = (
            t.background,
            t.foreground,
            t.muted_foreground,
            t.border,
            t.muted,
        );
        let side = if t.is_dark() {
            rgb(0x131315)
        } else {
            rgb(0xfafafa)
        };
        let mut nav = v_flex()
            .w(px(182.))
            .flex_shrink_0()
            .h_full()
            .pb_5()
            .gap_1()
            .bg(side)
            .border_r_1()
            .border_color(line)
            .child(chrome::brand());
        for (i, (z, e, icon)) in NAV.iter().copied().enumerate() {
            if i == 5 {
                nav = nav.child(div().flex_1())
            }
            nav = nav.child(
                h_flex()
                    .id(("nav", i))
                    .mx_3()
                    .cursor_pointer()
                    .rounded_md()
                    .h(px(38.))
                    .px_3()
                    .gap_3()
                    .hover(move |v| v.bg(hover))
                    .when(self.page == i, |v| {
                        v.bg(hover).font_weight(FontWeight::SEMIBOLD)
                    })
                    .child(ico(icon))
                    .child(self.tr(z, e))
                    .on_click(cx.listener(move |s, _, _, cx| s.navigate(i, cx))),
            )
        }
        let (z, e, _) = NAV[self.page];
        let caption = self.caption(
            h_flex()
                .gap_3()
                .child(
                    div()
                        .text_2xl()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(self.tr(z, e)),
                )
                .when(self.page == 0, |v| {
                    v.child(
                        div()
                            .rounded_full()
                            .bg(hover)
                            .px_2()
                            .text_xs()
                            .child(self.visible.len().to_string()),
                    )
                }),
            window,
            cx,
        );
        let mut main = v_flex().flex_1().min_h_0().px_6().pb_6().gap_4();
        if let Some(p) = &self.pending {
            let text = match p {
                Pending::Registration(snapshot) => {
                    let a = self.active.as_ref().filter(|a| a.id == snapshot.id);
                    format!(
                        "确认软件已经卸载，再移除这条安装记录。卸载程序缺失也可能是安装损坏。\n\n软件　{}\n卸载程序　{}\n注册表　{}\n\n仅备份并移除这条登记，Windows 已安装列表将不再显示它。不会运行卸载程序，也不会删除文件或配置。\n\n随后将扫描关联残留，请逐项核对。可在隔离区恢复登记，恢复不会重新安装软件。{}",
                        snapshot.name,
                        a.and_then(|a| a.missing_uninstaller.as_deref())
                            .map(|p| p.display().to_string())
                            .unwrap_or_default(),
                        a.map(win::registry_path).unwrap_or_default(),
                        if snapshot.id.starts_with("HKLM:") {
                            "\n\n这是全机记录，影响所有用户，可能需要管理员权限。"
                        } else {
                            ""
                        }
                    )
                }
                Pending::AutoCleanup => format!(
                    "启用后，每次启动图形界面都会永久删除保留满 {} 天的新备份。仅限本次启用后新增且通过内容校验的项目。旧备份不受影响。删除无法撤销。",
                    self.retention
                ),
                Pending::Expired(rows) => format!(
                    "永久删除以下 {} 项备份，无法撤销。\n\n{}",
                    rows.len(),
                    rows.iter()
                        .map(|r| format!("{}  ·  {}", r.source, r.summary(rc_core::now())))
                        .collect::<Vec<_>>()
                        .join("\n")
                ),
                Pending::Batch(apps) => format!(
                    "即将依次卸载 {} 个应用。请保存工作，官方卸载器的改动可能无法恢复。遇到失败或取消会停止队列。\n\n{}",
                    apps.len(),
                    apps.iter()
                        .map(|a| format!("{}\n{}", a.name, engine::preview(a).unwrap_or_default()))
                        .collect::<Vec<_>>()
                        .join("\n\n")
                ),
                Pending::Official(_) => format!(
                    "{}\n请先保存工作。官方卸载器可能删除个人数据，无法通过本工具撤销。\n{}",
                    self.active.as_ref().map(|a| a.name.as_str()).unwrap_or(""),
                    self.active
                        .as_ref()
                        .and_then(|a| engine::preview(a).ok())
                        .unwrap_or_default()
                ),
                Pending::Move => format!(
                    "请核对路径和个人数据。目录会整体移入隔离区，勾选的 HKCU 配置键会在原位置改名备份，软件将无法读取原配置。\n{}",
                    self.checked
                        .iter()
                        .map(|&i| self.results[i].path.display().to_string())
                        .collect::<Vec<_>>()
                        .join("\n")
                ),
                Pending::Purge(id) => format!(
                    "永久删除以下隔离备份，无法撤销！\n{}",
                    self.records
                        .iter()
                        .find(|r| &r.id == id)
                        .map(|r| format!("原位置 {}\n隔离位置 {}", r.source, r.destination))
                        .unwrap_or_default()
                ),
                Pending::Restore(id) => format!(
                    "恢复至原位置，已有文件或注册表键不会被覆盖。\n{}",
                    self.records
                        .iter()
                        .find(|r| &r.id == id)
                        .map(|r| r.source.clone())
                        .unwrap_or_default()
                ),
            };
            if matches!(p, Pending::Official(_) | Pending::Batch(_) | Pending::Move)
                && !self.processes.is_empty()
            {
                let action = p.clone();
                let mut list = v_flex()
                    .id("running")
                    .max_h(px(164.))
                    .overflow_y_scroll()
                    .gap_2()
                    .child(
                        h_flex()
                            .justify_between()
                            .child(self.tr(
                                "以下程序仍在运行，请先保存工作",
                                "Save your work before closing these programs",
                            ))
                            .child(
                                Button::new("refresh-running")
                                    .label(self.tr("重新检查", "Recheck"))
                                    .on_click(cx.listener(move |s, _, _, cx| {
                                        s.prepare(action.clone(), cx)
                                    })),
                            ),
                    );
                for (i, proc) in self.processes.iter().enumerate() {
                    let proc = proc.clone();
                    list = list.child(
                        h_flex()
                            .gap_2()
                            .child(div().flex_1().truncate().text_xs().child(proc.label()))
                            .child(
                                Button::new(("close-proc", i))
                                    .label(self.tr("请求正常关闭", "Request close"))
                                    .on_click(cx.listener(move |s, _, _, cx| {
                                        s.status = match win::process::request_close(&proc) {
                                            Ok(0) => {
                                                "没有可关闭的窗口，请手动退出后重新检查".into()
                                            }
                                            Ok(n) => format!(
                                                "已向 {n} 个窗口发送请求，请处理保存提示后重新检查"
                                            ),
                                            Err(e) => e,
                                        };
                                        cx.notify()
                                    })),
                            ),
                    );
                }
                main = main.child(list);
            }
            main = main
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(self.tr("确认操作", "Confirm action")),
                )
                .child(
                    div()
                        .id("confirm")
                        .overflow_y_scroll()
                        .flex_1()
                        .border_1()
                        .rounded_lg()
                        .border_color(line)
                        .p_4()
                        .child(text),
                )
                .child(
                    h_flex()
                        .gap_3()
                        .child(
                            Button::new("abort")
                                .label(self.tr("取消", "Cancel"))
                                .on_click(cx.listener(|s, _, _, cx| {
                                    s.pending = None;
                                    cx.notify()
                                })),
                        )
                        .child(
                            Button::new("apply")
                                .danger()
                                .label(if matches!(p, Pending::Registration(_)) {
                                    self.tr("备份并移除记录", "Back up and remove")
                                } else {
                                    self.tr("确认执行", "Confirm")
                                })
                                .on_click(cx.listener(|s, _, _, cx| s.execute(cx))),
                        ),
                )
        } else {
            main = main.child(div().flex_1().min_h_0().child(if self.page == 0 {
                self.software(window, cx)
            } else {
                self.other(cx)
            }))
        }
        main = main.child(
            h_flex()
                .gap_2()
                .min_h(px(22.))
                .text_xs()
                .text_color(muted)
                .child(ico("shield-check"))
                .child(div().flex_1().child(if self.status.is_empty() {
                    self.tr(
                        "本地运行   ·   清理前需确认",
                        "Local only   ·   Review required",
                    )
                    .to_string()
                } else {
                    self.status.clone()
                }))
                .when(self.cancel.is_some(), |v| {
                    v.child(format!("{} 次检查", self.cancel.as_ref().unwrap().count()))
                        .child(
                            Button::new("pause")
                                .label(if self.cancel.as_ref().unwrap().paused() {
                                    self.tr("继续", "Resume")
                                } else {
                                    self.tr("暂停", "Pause")
                                })
                                .on_click(cx.listener(|s, _, _, cx| {
                                    if let Some(c) = &s.cancel {
                                        c.toggle();
                                        cx.notify()
                                    }
                                })),
                        )
                        .child(
                            Button::new("cancel")
                                .label(self.tr("取消扫描", "Cancel"))
                                .on_click(cx.listener(|s, _, _, _| {
                                    if let Some(c) = &s.cancel {
                                        c.cancel()
                                    }
                                })),
                        )
                }),
        );
        h_flex()
            .size_full()
            .text_sm()
            .text_color(fg)
            .bg(bg)
            .child(nav)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(caption)
                    .child(main),
            )
            .on_drop(cx.listener(|s, paths: &ExternalPaths, _, cx| {
                if !s.busy
                    && let Some(p) = paths.paths().first()
                {
                    s.page = 1;
                    s.identify(p.display().to_string(), cx)
                }
            }))
    }
}
pub fn run(target: Option<String>) {
    gpui_kit::application()
        .with_assets(AppAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit()
                }
            })
            .detach();
            let bounds = Bounds::centered(None, size(px(1120.), px(740.)), cx);
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(900.), px(580.))),
                    titlebar: Some(TitlebarOptions {
                        title: Some("RustClean  ·  净卸".into()),
                        appears_transparent: true,
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                cx,
                move |w, cx| cx.new(|cx| Desk::new(target, w, cx)),
            )
            .detach_and_log_err(cx);
        })
}
