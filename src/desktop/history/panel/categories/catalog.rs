//! Mixed built-in and user-defined category order. Built-in order continues
//! to use ClipboardConfig; a custom position travels with the category.
use super::*;

const META: char = '\u{1e}';
// Built-in display overrides belong to stable filter IDs, never translated names.
const BUILTIN: char = '\u{1d}';

#[derive(Clone, Default, PartialEq, Eq)]
pub(in crate::desktop::history) struct Decoration {
    pub(in crate::desktop::history::panel) icon: String,
    pub(super) hide: bool,
    hidden: bool,
    position: Option<usize>,
}

fn encode(name: &str, style: Option<&Decoration>) -> String {
    let Some(style) =
        style.filter(|d| d.position.is_some() || !d.icon.is_empty() || d.hide || d.hidden)
    else {
        return format!("{}{name}", tags::CATEGORY);
    };
    format!(
        "{}{name}{META}{}:{}:{}",
        tags::CATEGORY,
        style.position.map(|p| p.to_string()).unwrap_or_default(),
        u8::from(style.hide) | (u8::from(style.hidden) << 1),
        style.icon
    )
}

pub(in crate::desktop::history) fn decode(raw: &str) -> (&str, Option<Decoration>) {
    let Some((name, data)) = raw.split_once(META) else {
        return (raw, None);
    };
    let mut fields = data.splitn(3, ':');
    let position = fields.next().and_then(|v| v.parse().ok());
    let flags = match fields.next() {
        Some("0") => 0,
        Some("1") => 1,
        Some("2") => 2,
        Some("3") => 3,
        _ => return (name, None),
    };
    let icon = fields.next().unwrap_or_default();
    if icon.encode_utf16().count() > 24 || icon.chars().any(char::is_control) {
        return (name, None);
    }
    (
        name,
        Some(Decoration {
            icon: icon.to_owned(),
            hide: flags & 1 != 0,
            hidden: flags & 2 != 0,
            position,
        }),
    )
}

// Store the ordered catalog independently of item labels. A name without
// an associated clipboard row is a real category, including after expiry.
#[derive(Clone, Default, PartialEq, Eq)]
pub(in crate::desktop::history) struct Catalog {
    pub names: Vec<String>,
    pub styles: std::collections::BTreeMap<String, Decoration>,
    pub builtins: std::collections::BTreeMap<usize, (String, Decoration)>,
}

impl Catalog {
    pub const LIMIT: usize = 4096;
    pub const MAX_ROWS: usize = Self::LIMIT + FILTERS.len();
    // UTF-8 name, icon (24 UTF-16 units), numeric position and separators.
    pub const MAX_ENTRY: usize = 80 * 4 + 24 * 3 + 32;

    pub fn is_empty(&self) -> bool {
        self.names.is_empty() && self.builtins.is_empty()
    }

    fn valid(name: &str) -> bool {
        !name.is_empty()
            && name.trim() == name
            && name.chars().count() <= 80
            && !name.chars().any(char::is_control)
    }

    fn insert(&mut self, name: String, style: Decoration) {
        if let std::collections::btree_map::Entry::Vacant(slot) = self.styles.entry(name) {
            self.names.push(slot.key().clone());
            slot.insert(style);
        }
    }

    // Keep any edits made before the first asynchronous read completed.
    pub fn merge(&mut self, mut older: Self) {
        for (id, style) in older.builtins {
            self.builtins.entry(id).or_insert(style);
        }
        for name in older.names {
            let style = older.styles.remove(&name).unwrap_or_default();
            self.insert(name, style);
        }
    }

    pub fn serialize(&self) -> String {
        self.names
            .iter()
            .map(|name| encode(name, self.styles.get(name)))
            .chain(self.builtins.iter().map(|(id, (name, style))| {
                format!("{BUILTIN}{id}{META}{}", encode(name, Some(style)))
            }))
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub fn parse(raw: &str) -> Option<Self> {
        let mut catalog = Self::default();
        for line in raw.split('\n') {
            if let Some(record) = line.strip_prefix(BUILTIN) {
                let (id, label) = record.split_once(META)?;
                let index = id.parse::<usize>().ok()?;
                let (name, style) = decode(label.strip_prefix(tags::CATEGORY)?);
                if index >= FILTERS.len()
                    || index.to_string() != id
                    || line.len() > Self::MAX_ENTRY
                    || !Self::valid(name)
                    || encode(name, style.as_ref()) != label
                    || catalog.builtins.contains_key(&index)
                {
                    return None;
                }
                catalog
                    .builtins
                    .insert(index, (name.to_owned(), style.unwrap_or_default()));
                continue;
            }
            let (name, style) = decode(line.strip_prefix(tags::CATEGORY)?);
            if catalog.names.len() >= Self::LIMIT
                || line.len() > Self::MAX_ENTRY
                || !Self::valid(name)
                || catalog.styles.contains_key(name)
                || encode(name, style.as_ref()) != line
            {
                return None;
            }
            catalog.insert(name.to_owned(), style.unwrap_or_default());
        }
        Some(catalog)
    }

    // Older archives recorded categories only on their associated rows.
    // Recover them before retention removes any expired rows.
    pub fn legacy(entries: &VecDeque<Item>) -> Self {
        let mut catalog = Self::default();
        for entry in entries {
            for raw in entry
                .tag
                .lines()
                .filter_map(|s| s.strip_prefix(tags::CATEGORY))
            {
                let (name, style) = decode(raw);
                if Self::valid(name) {
                    catalog.insert(name.to_owned(), style.unwrap_or_default());
                }
            }
        }
        catalog
    }
}

impl History {
    pub(in crate::desktop::history::panel) fn apply_categories(&mut self) {
        for entry in &mut self.entries {
            if !entry.tag.contains(tags::CATEGORY) {
                continue;
            }
            let labels = entry
                .labels()
                .map(|(name, category)| {
                    if category {
                        encode(name, self.catalog.styles.get(name))
                    } else {
                        name.to_owned()
                    }
                })
                .collect::<Vec<_>>()
                .join("\n");
            entry.tag = labels;
        }
    }
}

#[derive(Clone, Debug)]
pub(in crate::desktop::history::panel) struct Slot {
    pub builtin: Option<usize>,
    pub name: String,
    pub title: String,
}
impl Slot {
    pub fn hidden(&self, h: &History) -> bool {
        match self.builtin {
            Some(0) => false,
            Some(i) => h.options.hidden & (1 << i) != 0,
            None => h.catalog.styles.get(&self.name).is_some_and(|d| d.hidden),
        }
    }

    pub fn set_hidden(&self, h: &mut History, hidden: bool) {
        match self.builtin {
            Some(0) => return,
            Some(i) if hidden => h.options.hidden |= 1 << i,
            Some(i) => h.options.hidden &= !(1 << i),
            None => {
                h.catalog
                    .styles
                    .entry(self.name.clone())
                    .or_default()
                    .hidden = hidden;
                h.apply_categories();
            }
        }
        if hidden && self.builtin.is_some_and(|i| FILTERS[i].0 == h.filter) {
            h.filter = Filter::All;
        }
    }

    pub fn active(&self, history: &History, nav: &Navigation) -> bool {
        let custom = nav
            .tag
            .as_ref()
            .filter(|s| history.catalog.names.contains(*s));
        match self.builtin {
            Some(i) => custom.is_none() && history.filter == FILTERS[i].0,
            None => custom == Some(&self.name),
        }
    }
    pub fn choose(&self, history: &mut History, nav: &mut Navigation) {
        if let Some(i) = self.builtin {
            history.filter = FILTERS[i].0;
            if nav
                .tag
                .as_ref()
                .is_some_and(|s| history.catalog.names.contains(s))
            {
                nav.tag = None;
            }
        } else {
            history.filter = Filter::All;
            nav.tag = Some(self.name.clone());
        }
        nav.drawer = None;
        nav.reset_rows();
    }
}

pub(in crate::desktop::history::panel) fn visible_slots(h: &History) -> Vec<Slot> {
    let mut visible = slots(h);
    visible.retain(|slot| !slot.hidden(h));
    visible
}

fn display_title(name: &str, style: Option<&Decoration>) -> String {
    match style.filter(|s| !s.icon.is_empty()) {
        Some(s) if s.hide => s.icon.clone(),
        Some(s) => format!("{} {name}", s.icon),
        None => name.to_owned(),
    }
}

pub(in crate::desktop::history::panel) fn slots(history: &History) -> Vec<Slot> {
    let mut result = history
        .options
        .order
        .iter()
        .map(|&i| {
            let custom = history.catalog.builtins.get(&i);
            let name = custom.map_or_else(|| tr(FILTERS[i].1), |(name, _)| name.as_str());
            Slot {
                builtin: Some(i),
                title: display_title(name, custom.map(|(_, style)| style)),
                name: name.to_owned(),
            }
        })
        .collect::<Vec<_>>();
    let mut custom = history
        .catalog
        .names
        .iter()
        .map(|name| {
            let style = history.catalog.styles.get(name);
            let title = display_title(name, style);
            (
                style.and_then(|s| s.position).unwrap_or(usize::MAX),
                Slot {
                    builtin: None,
                    name: name.clone(),
                    title,
                },
            )
        })
        .collect::<Vec<_>>();
    custom.sort_by_key(|(index, _)| *index);
    for (index, slot) in custom {
        result.insert(index.min(result.len()), slot);
    }
    result
}

pub(in crate::desktop::history::panel) fn reorder(
    history: &mut History,
    mut order: Vec<Slot>,
    from: usize,
    to: usize,
    after: bool,
) {
    if from == to || from >= order.len() || to >= order.len() {
        return;
    }
    let moved = order.remove(from);
    order.insert(to + usize::from(after) - usize::from(from < to), moved);
    let mut builtin = 0;
    for (i, slot) in order.into_iter().enumerate() {
        if let Some(key) = slot.builtin {
            history.options.order[builtin] = key;
            builtin += 1;
        } else {
            history
                .catalog
                .styles
                .entry(slot.name)
                .or_default()
                .position = Some(i);
        }
    }
    history.apply_categories();
}

pub(in crate::desktop::history::panel) fn reset(history: &mut History) {
    history.options.order = std::array::from_fn(|i| i);
    history.options.hidden = 0;
    history.catalog.builtins.clear();
    for style in history.catalog.styles.values_mut() {
        style.hidden = false;
        style.position = None;
    }
    history.apply_categories();
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn category_metadata_rejects_duplicate_or_malformed_records() {
        for raw in [
            "",
            "not a category",
            "\u{1f}a\n\u{1f}a",
            "\u{1f}a\u{1e}x:1:⭐",
            "\u{1f}\t",
            "\u{1d}9\u{1e}\u{1f}invalid",
            "\u{1d}1\u{1e}\u{1f}one\n\u{1d}1\u{1e}\u{1f}two",
            "\u{1f}a\u{1e}1:4:🔒",
        ] {
            assert!(Catalog::parse(raw).is_none());
        }
    }

    #[test]
    fn visibility_tracks_filter_ids_across_dragging_reopening_and_reset() {
        let mut h = History::default();
        h.catalog = Catalog::parse("\u{1f}work\u{1e}:1:📂").unwrap();
        h.catalog
            .builtins
            .insert(2, ("Notes".into(), Decoration::default()));
        let all = slots(&h);
        assert_eq!(all[2].title, "Notes");
        assert_eq!(all[9].title, "📂");
        all[0].set_hidden(&mut h, true);
        all[2].set_hidden(&mut h, true);
        all[9].set_hidden(&mut h, true);
        assert_eq!(h.options.hidden, 1 << 2);
        reorder(&mut h, all, 2, 5, true);
        h.catalog = Catalog::parse(&h.catalog.serialize()).unwrap();
        assert_eq!(visible_slots(&h).len(), 8);
        assert!(slots(&h)[5].hidden(&h));
        assert_eq!(slots(&h)[5].title, "Notes");
        assert!(slots(&h)[9].hidden(&h));
        reset(&mut h);
        assert_eq!(visible_slots(&h).len(), 10);
        assert_eq!(slots(&h)[9].title, "📂");
        assert!(h.catalog.builtins.is_empty());
    }

    #[test]
    fn drag_across_builtin_rows_preserves_the_icon_and_the_hidden_title() {
        let mut history = History::default();
        history.catalog.names.push("food".into());
        history.catalog.styles.insert(
            "food".into(),
            Decoration {
                position: None,
                icon: "🍐".into(),
                hide: true,
                hidden: false,
            },
        );
        let before = slots(&history);
        reorder(&mut history, before, 9, 1, false);
        let after = slots(&history);
        assert_eq!(after[1].title, "🍐");
        assert_eq!(after[1].name, "food");
        let raw = encode("food", history.catalog.styles.get("food"));
        let (name, metadata) = decode(raw.strip_prefix(tags::CATEGORY).unwrap());
        assert_eq!(name, "food");
        assert_eq!(metadata.unwrap().position, Some(1));
    }
}
