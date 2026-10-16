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
