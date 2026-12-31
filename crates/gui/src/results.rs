use rc_core::{Item, Risk};
use std::collections::{BTreeMap, BTreeSet};
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(super) enum Group {
    Files,
    Cache,
    Registry,
    Protected,
}
impl Group {
    fn of(item: &Item) -> Self {
        match item.risk {
            Risk::Protected => Self::Protected,
            Risk::Cache => Self::Cache,
            Risk::Review if item.registry.is_some() => Self::Registry,
            Risk::Review => Self::Files,
        }
    }
    pub fn title(self, en: bool) -> &'static str {
        let (zh, en_label) = match self {
            Self::Files => ("文件与应用数据", "Files & app data"),
            Self::Cache => ("缓存与临时文件", "Caches"),
            Self::Registry => ("当前用户的注册表配置", "User registry settings"),
            Self::Protected => ("受保护项与系统关联", "Protected items and references"),
        };
        if en { en_label } else { zh }
    }
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Row {
    Header(Group, usize),
    Item(usize),
}
#[derive(Default)]
pub(super) struct Tree {
    groups: BTreeMap<Group, Vec<usize>>,
    collapsed: BTreeSet<Group>,
    pub rows: Vec<Row>,
}
impl Tree {
    pub fn reset(&mut self, items: &[Item]) {
        self.groups.clear();
        self.collapsed.clear();
        for (i, item) in items.iter().enumerate() {
            self.groups.entry(Group::of(item)).or_default().push(i)
        }
        self.refresh()
    }
    pub fn collapsed(&self, group: Group) -> bool {
        self.collapsed.contains(&group)
    }
    pub fn selected(&self, group: Group, chosen: &BTreeSet<usize>) -> usize {
        self.groups[&group]
            .iter()
            .filter(|i| chosen.contains(i))
            .count()
    }
    pub fn toggle(&mut self, group: Group) {
        if !self.collapsed.remove(&group) {
            self.collapsed.insert(group);
        }
        self.refresh()
    }
    fn refresh(&mut self) {
        self.rows.clear();
        for (&group, items) in &self.groups {
            self.rows.push(Row::Header(group, items.len()));
            if !self.collapsed.contains(&group) {
                self.rows.extend(items.iter().copied().map(Row::Item))
            }
        }
    }
}
#[test]
fn folding_preserves_source_indices() {
    let mut tree = Tree::default();
    let items = [Risk::Protected, Risk::Review, Risk::Cache, Risk::Review].map(|risk| Item {
        risk,
        path: "fixture".into(),
        bytes: 0,
        reason: String::new(),
        registry: None,
        stamp: None,
    });
    tree.reset(&items);
    tree.toggle(Group::Files);
    assert_eq!(tree.selected(Group::Files, &BTreeSet::from([1, 3])), 2);
    assert_eq!(
        tree.rows,
        [
            Row::Header(Group::Files, 2),
            Row::Header(Group::Cache, 1),
            Row::Item(2),
            Row::Header(Group::Protected, 1),
            Row::Item(0)
        ]
    );
    tree.reset(&[]);
    assert!(tree.rows.is_empty());
}
