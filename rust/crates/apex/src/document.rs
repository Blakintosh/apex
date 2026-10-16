//! The open install as one GPUI entity: the asset store, which assets have problems, and its revision. The Explorer,
//! the editor tabs and the inspector all read it; edits go through it so every view sees the same state.

use std::collections::HashSet;

use ap_model::record::RecordId;
use ap_model::store::AssetStore;
use ap_model::view::RecordView;

pub struct Document {
    pub store: AssetStore,
    /// Assets with a validation problem (AP-PROP); the Explorer's `is:problems` and its dots read it.
    pub problems: HashSet<RecordId>,
}

impl Document {
    pub fn new(store: AssetStore) -> Self {
        Document { store, problems: HashSet::new() }
    }

    /// `id` as the search sees it.
    pub fn view(&self, id: RecordId) -> RecordView<'_> {
        RecordView { store: &self.store, id, problems: self.problems.contains(&id) }
    }
}
