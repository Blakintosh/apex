//! Shipped assets as records (C# `MainViewModel.StockRecordFor`, AP-LIB-08, AP-LIB-12). A stock asset opened in the
//! editor needs what any open asset has: a [`RecordId`] for its tab, a type, and values for its form. The store gives it
//! one record per engine type and name, so a tab opened twice is one tab, and keeps it apart from the session:
//!
//! * it sits in a hidden GDT (not live, so [`AssetStore::gdts`] never lists it) and in no name index, so a lookup by
//!   name never finds it and a reference to it is no reference to a GDT asset;
//! * [`AssetStore::records`] and [`AssetStore::len`] leave it out, so the Explorer, counts, search, the save plan and
//!   the journal never see it;
//! * a rename's reference rewrite skips it.
//!
//! Nothing here is edited: the editor shows a stock record read-only, and its values are set once by
//! [`AssetStore::fill_stock`] when the helper has described the asset.

use crate::record::{Contents, GdtId, Record, RecordId, Values};

use super::{AssetStore, GdtFile};

/// The name of the hidden GDT every stock record sits in.
pub const STOCK_GDT: &str = "(stock)";

impl AssetStore {
    /// The record standing for the shipped asset `name` of `engine_type` (`XMODEL`, `WEAPON`...), made with no values
    /// the first time and the same one after. `type_name` is its kind until the helper says which deffile its fields
    /// belong to ([`AssetStore::fill_stock`]).
    pub fn stock_record(&mut self, engine_type: &str, name: &str, type_name: &str) -> RecordId {
        let key = (engine_type.to_owned(), name.to_owned());
        if let Some(known) = self.stock_records.get(&key) {
            return *known;
        }
        let gdt = self.stock_gdt();
        let ty = self.intern(type_name);
        let mut rec = Record::new(name.to_owned(), ty, None, gdt, Contents::in_memory(Values::new()));
        rec.stock = Some(Box::new(key.clone()));
        let id = self.push_record(rec);
        self.stock_records.insert(key, id);
        id
    }

    /// The record of a shipped asset, when one was made.
    pub fn find_stock(&self, engine_type: &str, name: &str) -> Option<RecordId> {
        self.stock_records.get(&(engine_type.to_owned(), name.to_owned())).copied()
    }

    /// Whether `id` stands for a shipped asset.
    pub fn is_stock(&self, id: RecordId) -> bool {
        self.records[id.index()].stock.is_some()
    }

    /// What the helper read: the deffile the fields belong to (the record's type, which the form is laid out by) and
    /// the fields themselves. The values are the record's baseline too, so nothing in it ever counts as changed.
    pub fn fill_stock(&mut self, id: RecordId, type_name: &str, values: Values) {
        let ty = self.intern(type_name);
        let rec = &mut self.records[id.index()];
        if rec.stock.is_none() {
            return;
        }
        rec.type_name = ty;
        rec.contents = Contents::in_memory(values.clone());
        rec.contents.baseline = Some(values);
        self.touch();
    }

    /// Tells views the record changed without changing it (the helper's other answers landed).
    pub fn touch_stock(&mut self) {
        self.touch();
    }

    fn stock_gdt(&mut self) -> GdtId {
        if let Some(gdt) = self.stock_gdt {
            return gdt;
        }
        let id = GdtId(self.gdts.len() as u32);
        let mut file = GdtFile::new(STOCK_GDT.to_owned(), None, None);
        file.live = false;
        self.gdts.push(file);
        self.stock_gdt = Some(id);
        id
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use ap_gdt::encoding::GdtEncoding;

    use super::*;
    use crate::store::MemorySource;

    fn store() -> AssetStore {
        AssetStore::new(Arc::new(MemorySource::new()), GdtEncoding::for_code_page(1252))
    }

    #[test]
    fn ap_lib_12_one_record_per_engine_type_and_name() {
        let mut s = store();
        let a = s.stock_record("WEAPON", "ar_standard", "weapon");
        let again = s.stock_record("WEAPON", "ar_standard", "weapon");
        let other_type = s.stock_record("XMODEL", "ar_standard", "xmodel");
        assert_eq!(a, again);
        assert_ne!(a, other_type);
        assert_eq!(s.find_stock("WEAPON", "ar_standard"), Some(a));
        assert_eq!(s.find_stock("weapon", "ar_standard"), None, "the engine type is compared as the helper spells it");
        assert!(s.is_stock(a));
        assert_eq!(s.record(a).stock(), Some(("WEAPON", "ar_standard")));
    }

    #[test]
    fn ap_lib_06_stock_records_are_in_no_listing_name_index_or_count() {
        let mut s = store();
        let g = s.create_gdt("source_data/mine.gdt", true).unwrap();
        let local = s.create_asset("ar_standard", "bulletweapon", g).unwrap();
        let stock = s.stock_record("WEAPON", "ar_standard", "weapon");
        assert_eq!(s.len(), 1);
        assert_eq!(s.records().map(|(id, _)| id).collect::<Vec<_>>(), vec![local]);
        assert_eq!(s.find("ar_standard"), Some(local), "a name finds the GDT asset, never the stock one");
        assert_eq!(s.all_named("ar_standard"), &[local]);
        assert_eq!(s.gdts().count(), 1, "the hidden GDT is not listed");
        assert!(s.record(stock).is_live());
        assert_eq!(s.gdt(s.record(stock).gdt()).name(), STOCK_GDT);
    }

    #[test]
    fn ap_lib_08_filling_a_record_sets_its_type_and_values_and_counts_nothing_changed() {
        let mut s = store();
        let id = s.stock_record("WEAPON", "ar_standard", "weapon");
        let before = s.revision();
        let values: Values = [("damage", "50".to_owned()), ("fireType", "Full Auto".to_owned())].into_iter().collect();
        s.fill_stock(id, "bulletweapon", values);
        assert!(s.revision() > before);
        assert_eq!(s.record(id).type_name(), "bulletweapon");
        assert_eq!(s.value(id, "DAMAGE"), Some("50"));
        assert_eq!(s.change_count(id), 0);
        assert_eq!(s.session_change_count(), 0);
    }

    #[test]
    fn ap_lib_08_a_rename_does_not_rewrite_a_stock_record() {
        let mut s = store();
        let g = s.create_gdt("source_data/mine.gdt", true).unwrap();
        s.create_asset("mine_gun", "bulletweapon", g).unwrap();
        let stock = s.stock_record("WEAPON", "other", "weapon");
        s.fill_stock(stock, "bulletweapon", [("parent", "mine_gun".to_owned())].into_iter().collect());
        let local = s.find("mine_gun").unwrap();
        s.rename(local, "renamed_gun", &[]).unwrap();
        assert_eq!(s.value(stock, "parent"), Some("mine_gun"));
    }
}
