//! What the user keeps about assets between visits: recently opened ones (Ctrl+E), pinned assets and GDTs, the GDT
//! last used as a target, and the assets Copy or Cut put aside for Paste (AP-BRW-13, AP-BRW-39, AP-BRW-47). Plain
//! data, kept by name, so renames follow, a reload keeps it, and the settings file reads and writes it as it is.

use ap_gdt::edits::eq_ignore_case;
use ap_model::record::RecordId;

/// Recents stop here (AP-BRW-47).
pub const RECENT_MAX: usize = 30;

/// Assets set aside by Copy or Cut, with the text Apex put on the system clipboard for them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Clip {
    pub ids: Vec<RecordId>,
    pub cut: bool,
    pub text: String,
}

#[derive(Clone, Debug, Default)]
pub struct Nav {
    /// Newest first, de-duplicated by name ignoring case.
    pub recent: Vec<String>,
    /// This session's opens with their GDT (name, full GDT name), newest first: two assets of one name in different
    /// GDTs are two recents, each opening its own. `ui.json` keeps names alone, so older recents resolve by name.
    pub recent_in: Vec<(String, String)>,
    /// Pinned assets, by name, in the order pinned.
    pub pinned: Vec<String>,
    /// Pinned GDTs, by full relative name; they lead the GDT tree.
    pub pinned_gdts: Vec<String>,
    /// The GDT an asset was last put in, offered first next time (by full relative name).
    pub last_gdt: Option<String>,
    pub clip: Option<Clip>,
}

impl Nav {
    /// Records an opened asset as the newest recent.
    pub fn add_recent(&mut self, name: &str) {
        self.recent.retain(|r| !eq_ignore_case(r, name));
        self.recent.insert(0, name.to_owned());
        self.recent.truncate(RECENT_MAX);
    }

    /// Records an opened asset, in its GDT, as the newest recent.
    pub fn add_recent_in(&mut self, name: &str, gdt: &str) {
        self.add_recent(name);
        self.recent_in.retain(|(n, g)| !(eq_ignore_case(n, name) && eq_ignore_case(g, gdt)));
        self.recent_in.insert(0, (name.to_owned(), gdt.to_owned()));
        self.recent_in.truncate(RECENT_MAX);
    }

    /// The recents as assets, newest first, each once: this session's opens in their own GDTs (`find_in` by name and
    /// GDT, falling back to `find` when that GDT is gone), then the older names (`find`: the first asset so named).
    pub fn resolve_recent(
        &self,
        find_in: impl Fn(&str, &str) -> Option<RecordId>,
        find: impl Fn(&str) -> Option<RecordId>,
    ) -> Vec<RecordId> {
        let mut out: Vec<RecordId> = Vec::new();
        let mut push = |id: Option<RecordId>| {
            if let Some(id) = id.filter(|id| !out.contains(id)) {
                out.push(id);
            }
        };
        for (name, gdt) in &self.recent_in {
            push(find_in(name, gdt).or_else(|| find(name)));
        }
        for name in &self.recent {
            if !self.recent_in.iter().any(|(n, _)| eq_ignore_case(n, name)) {
                push(find(name));
            }
        }
        out.truncate(RECENT_MAX);
        out
    }

    pub fn is_pinned(&self, name: &str) -> bool {
        self.pinned.iter().any(|p| eq_ignore_case(p, name))
    }

    /// Pins or unpins `name`; returns whether it is pinned now.
    pub fn toggle_pinned(&mut self, name: &str) -> bool {
        match self.pinned.iter().position(|p| eq_ignore_case(p, name)) {
            Some(i) => {
                self.pinned.remove(i);
                false
            }
            None => {
                self.pinned.push(name.to_owned());
                true
            }
        }
    }

    pub fn is_gdt_pinned(&self, gdt: &str) -> bool {
        self.pinned_gdts.iter().any(|p| eq_ignore_case(p, gdt))
    }

    /// Pins or unpins a GDT; returns whether it is pinned now.
    pub fn toggle_gdt_pinned(&mut self, gdt: &str) -> bool {
        match self.pinned_gdts.iter().position(|p| eq_ignore_case(p, gdt)) {
            Some(i) => {
                self.pinned_gdts.remove(i);
                false
            }
            None => {
                self.pinned_gdts.push(gdt.to_owned());
                true
            }
        }
    }

    /// An asset was renamed: recents and pins follow it (0.4.4 left them on the old name).
    pub fn rename(&mut self, from: &str, to: &str) {
        for list in [&mut self.recent, &mut self.pinned] {
            for name in list.iter_mut() {
                if eq_ignore_case(name, from) {
                    *name = to.to_owned();
                }
            }
        }
        self.recent.dedup_by(|a, b| eq_ignore_case(a, b));
        for (name, _) in &mut self.recent_in {
            if eq_ignore_case(name, from) {
                *name = to.to_owned();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ap_brw_47_recents_are_newest_first_deduplicated_and_capped() {
        let mut nav = Nav::default();
        nav.add_recent("a");
        nav.add_recent("b");
        nav.add_recent("A");
        assert_eq!(nav.recent, vec!["A", "b"]);
        for i in 0..40 {
            nav.add_recent(&format!("w{i}"));
        }
        assert_eq!(nav.recent.len(), RECENT_MAX);
        assert_eq!(nav.recent[0], "w39");
    }

    #[test]
    fn ap_brw_47_two_assets_of_one_name_in_different_gdts_are_two_recents_each_in_its_own_gdt() {
        // Older recents, from ui.json: names only.
        let mut nav = Nav { recent: vec!["old".to_owned()], ..Nav::default() };
        nav.add_recent_in("wpn_ar", "source_data/zm.gdt");
        nav.add_recent_in("nade", "source_data/b.gdt");
        nav.add_recent_in("WPN_AR", "source_data/mp.gdt");
        assert_eq!(nav.recent, vec!["WPN_AR", "nade", "old"], "ui.json still keeps one name each");
        let id = |n: usize| RecordId::from_index(n);
        let find_in = |name: &str, gdt: &str| match (name.to_ascii_lowercase().as_str(), gdt) {
            ("wpn_ar", "source_data/zm.gdt") => Some(id(1)),
            ("wpn_ar", "source_data/mp.gdt") => Some(id(2)),
            ("nade", _) => Some(id(3)),
            _ => None,
        };
        // By name alone, the first in load order: zm's.
        let find = |name: &str| match name.to_ascii_lowercase().as_str() {
            "wpn_ar" => Some(id(1)),
            "nade" => Some(id(3)),
            "old" => Some(id(4)),
            _ => None,
        };
        assert_eq!(nav.resolve_recent(find_in, find), vec![id(2), id(3), id(1), id(4)]);
        // Opening one again moves only it; a GDT that left falls back to the name.
        nav.add_recent_in("wpn_ar", "source_data/zm.gdt");
        assert_eq!(nav.resolve_recent(find_in, find), vec![id(1), id(2), id(3), id(4)]);
        let gone = |_: &str, _: &str| None;
        assert_eq!(nav.resolve_recent(gone, find), vec![id(1), id(3), id(4)]);
        nav.rename("wpn_ar", "wpn_ar2");
        assert!(nav.recent_in.iter().all(|(n, _)| n != "wpn_ar"));
    }

    #[test]
    fn ap_brw_13_pins_toggle_by_name_ignoring_case() {
        let mut nav = Nav::default();
        assert!(nav.toggle_pinned("Gun"));
        assert!(nav.is_pinned("gun"));
        assert!(!nav.toggle_pinned("GUN"));
        assert!(!nav.is_pinned("gun"));
        assert!(nav.toggle_gdt_pinned("source_data/zm.gdt"));
        assert!(nav.is_gdt_pinned("SOURCE_DATA/ZM.GDT"));
    }

    #[test]
    fn ap_brw_38_a_rename_moves_recents_and_pins_with_the_asset() {
        let mut nav = Nav::default();
        nav.add_recent("old");
        nav.toggle_pinned("old");
        nav.rename("OLD", "new");
        assert_eq!(nav.recent, vec!["new"]);
        assert_eq!(nav.pinned, vec!["new"]);
    }
}
