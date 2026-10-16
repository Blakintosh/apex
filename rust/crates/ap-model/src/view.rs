//! A store record seen through the search's [`AssetView`]: the Explorer's queries, the search menu and ref
//! suggestions run over these.

use std::ops::ControlFlow;

use ap_gdf::AssetSchema;

use crate::query::AssetView;
use crate::record::RecordId;
use crate::store::AssetStore;

/// One record for the search. `has_problems` comes from the caller, who keeps the problem index.
pub struct RecordView<'a> {
    pub store: &'a AssetStore,
    pub id: RecordId,
    pub problems: bool,
}

impl AssetView for RecordView<'_> {
    fn name(&self) -> &str {
        self.store.record(self.id).name()
    }

    fn type_name(&self) -> &str {
        self.store.record(self.id).type_name()
    }

    fn gdt_name(&self) -> &str {
        self.store.gdt(self.store.record(self.id).gdt()).name()
    }

    fn props(&self, visit: &mut dyn FnMut(&str, &str) -> ControlFlow<()>) {
        // Scanning reads the body without caching its values, so a prop: query over every asset stays cheap.
        for (k, v) in self.store.scan_values(self.id).iter() {
            if visit(k, v).is_break() {
                return;
            }
        }
    }

    fn extension_props(&self, visit: &mut dyn FnMut(&str, &str) -> ControlFlow<()>) {
        // The asset's `.gdtx` blocks: weapon-tech's `wtKick1` and the like are found by `prop:` as the GDT's own keys are.
        let Some(extensions) = self.store.extension_values_of(self.id) else { return };
        for (_, values) in extensions.iter() {
            for (k, v) in values.iter() {
                if visit(k, v).is_break() {
                    return;
                }
            }
        }
    }

    fn changed_this_session(&self) -> bool {
        self.store.record(self.id).has_session_edits()
    }

    fn has_problems(&self) -> bool {
        self.problems
    }

    fn schema(&self) -> Option<&AssetSchema> {
        self.store.schema(self.store.record(self.id).type_name()).map(|s| s.as_ref())
    }
}
