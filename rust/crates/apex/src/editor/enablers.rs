//! What enables a disabled row (AP-EDT-13): APE greys a row the deffile disables and says nothing; here the row says
//! which switch to flip. Finding out means re-running the deffile with each nearby switch flipped, so it is done only
//! for a row someone points at (its ⊘), for that row alone, off the UI thread.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use ap_gdf::{CiMap, PropertyKind};
use titanium::prelude::*;

use crate::guard::GuardedSpawn as _;

use super::AssetEditor;

/// The nearest switches and choices tried.
const MAX_CANDIDATES: usize = 24;
/// Options tried for a choice.
const MAX_OPTIONS: usize = 8;

impl AssetEditor {
    /// What row `i`'s disabled tooltip says: a shipped asset's reason, else what enables it once found, else the
    /// generic words (AP-PROP-42).
    pub(super) fn disabled_reason(&self, i: usize) -> SharedString {
        if self.stock.is_some() {
            return self.disabled_text().into();
        }
        match self.enablers.get(&i) {
            Some(how) => format!("Disabled by this type's deffile: {how}").into(),
            None => self.disabled_text().into(),
        }
    }

    /// The pointer came to row `i`'s ⊘: work out what would enable it.
    pub(super) fn find_enabler(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.stock.is_some() || self.enablers.contains_key(&i) || self.enabling.contains(&i) {
            return;
        }
        let (Some(overlay), Some(prop), Some(state)) = (self.overlay.clone(), self.form.props.get(i), self.states.get(i))
        else {
            return;
        };
        if !state.disabled || prop.ext.is_some() {
            return;
        }
        self.enabling.insert(i);
        let mut candidates: Vec<(usize, String, Vec<String>)> = Vec::new();
        for (j, p) in self.form.props.iter().enumerate() {
            let st = &self.states[j];
            if j == i || st.hidden || st.disabled || p.ext.is_some() || !overlay.affected_by(&p.def.key) {
                continue;
            }
            let tries: Vec<String> = match p.def.kind {
                PropertyKind::Toggle => vec![if st.value == "1" { "0" } else { "1" }.to_owned()],
                PropertyKind::Choice => st
                    .options
                    .as_ref()
                    .unwrap_or(&p.def.choices)
                    .iter()
                    .filter(|o| !o.eq_ignore_ascii_case(&st.value))
                    .take(MAX_OPTIONS)
                    .cloned()
                    .collect(),
                _ => continue,
            };
            candidates.push((j, p.def.key.clone(), tries));
        }
        candidates.sort_by_key(|(j, _, _)| j.abs_diff(i));
        candidates.truncate(MAX_CANDIDATES);
        let list: Vec<(String, Vec<String>)> = candidates.into_iter().map(|(_, k, t)| (k, t)).collect();
        let doc = self.document.read(cx);
        let rec = doc.store.record(self.id);
        let (type_name, name) = (rec.type_name().to_owned(), rec.name().to_owned());
        let mut effective = CiMap::new();
        for (k, v) in doc.store.effective_values(self.id).iter() {
            effective.insert(k, v.clone());
        }
        let runtime = doc.runtime.clone();
        let key = self.form.props[i].def.key.clone();
        let search_key = key.clone();
        let epoch: Arc<AtomicU64> = self.epoch.clone();
        let run = epoch.load(Ordering::Relaxed);
        let found = cx.guarded_spawn(move || {
            let cancelled = move || epoch.load(Ordering::Relaxed) != run;
            runtime.find_enablers(&type_name, &name, &effective, std::slice::from_ref(&search_key), &list, &cancelled)
        });
        cx.spawn_in(window, async move |this, cx| {
            let found = found.await.unwrap_or_default();
            this.update_in(cx, |e, _, cx| {
                e.enabling.remove(&i);
                if e.epoch.load(Ordering::Relaxed) != run {
                    return;
                }
                if let Some((by_key, value)) = found.get(&key)
                    && let Some(control) = e.form.find(by_key)
                {
                    let how = e.how_to_enable(control, value);
                    e.enablers.insert(i, how);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// "Bullet Impact Explode is Off. Set it to On to edit this."
    fn how_to_enable(&self, control: usize, value: &str) -> String {
        let def = &self.form.props[control].def;
        let shown = |v: &str| match def.kind {
            PropertyKind::Toggle => if v == "1" { "On" } else { "Off" }.to_owned(),
            PropertyKind::Choice => def.choice_label(v),
            _ => v.to_owned(),
        };
        let now = shown(&self.states[control].value);
        format!(
            "{} is {}. Set it to {} to edit this.",
            def.label,
            if now.is_empty() { "empty" } else { &now },
            shown(value)
        )
    }

    /// The values moved: what enabled a row before may not now, so rows forget it and ask again.
    pub(super) fn forget_enablers(&mut self) {
        self.epoch.fetch_add(1, Ordering::Relaxed);
        self.enablers.clear();
        self.enabling.clear();
    }
}
