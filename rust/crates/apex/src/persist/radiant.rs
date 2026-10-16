//! Radiant hears about Apex's changes as it hears about APE's (C# `MainViewModel.RadiantSync.cs`, AP-SAVE-30):
//! changed values go to the install's `gdtDB\live\changes.log` 250 ms after the last change, and a save runs
//! `gdtdb.exe /update`. Only with an install; Tools > Sync changes with Radiant turns it off (persisted), and so does
//! `APEX_NO_RADIANT_SYNC=1`. The change log is in the install, so a run with `APEX_WRITE_ROOT` set doesn't write it
//! unless the guard allows it there.

use std::collections::HashSet;
use std::path::Path;
use std::time::Duration;

use ap_files::WriteGuard;
use ap_files::radiant::{RadiantRecord, RadiantSync};
use ap_model::record::RecordId;
use ap_model::store::AssetStore;
use titanium::prelude::*;

use super::Persist;
use super::settings;

/// A scrub sends its last value, not every step.
const DELAY: Duration = Duration::from_millis(250);

#[derive(Default)]
pub struct RadiantState {
    sync: Option<RadiantSync>,
    /// Records sent before: a record back to its baseline is sent again (its values went back too).
    sent: HashSet<RecordId>,
    timer: Option<Task<()>>,
}

/// The sync for `root`, unless turned off for this run or outside the write guard.
pub fn sync_for(root: &Path, enabled: bool) -> Option<RadiantSync> {
    if std::env::var("APEX_NO_RADIANT_SYNC").is_ok_and(|v| v == "1") {
        return None;
    }
    let log = root.join("gdtDB").join("live").join("changes.log");
    WriteGuard::from_system().check(&log).ok()?;
    let sync = RadiantSync::new(root, |_, _| String::new());
    sync.set_enabled(enabled);
    Some(sync)
}

struct Owned {
    id: u64,
    type_name: String,
    name: String,
    values: Vec<(String, String)>,
    baseline: Option<Vec<(String, String)>>,
}

fn owned(store: &AssetStore, id: RecordId, prime: bool) -> Option<Owned> {
    let r = store.record(id);
    if !r.is_live() || !r.is_materialized() {
        return None;
    }
    let values: Vec<(String, String)> = store.values(id).iter().map(|(k, v)| (k.to_owned(), v.clone())).collect();
    let baseline = if prime {
        None
    } else {
        r.baseline().map(|b| b.iter().map(|(k, v)| (k.to_owned(), v.clone())).collect())
    };
    Some(Owned { id: id.index() as u64, type_name: r.type_name().to_owned(), name: r.name().to_owned(), values, baseline })
}

impl Persist {
    pub(super) fn start_radiant(&mut self, root: &Path, cx: &mut Context<Self>) {
        let enabled = settings::snapshot(cx).sync_with_radiant;
        self.radiant.sync = sync_for(root, enabled);
    }

    /// Values changed: tell Radiant 250 ms after the last change.
    pub(super) fn schedule_radiant(&mut self, cx: &mut Context<Self>) {
        if self.radiant.sync.is_none() {
            return;
        }
        self.radiant.timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(DELAY).await;
            this.update(cx, |p, cx| p.flush_radiant(cx)).ok();
        }));
    }

    fn send(&mut self, prime: bool, cx: &mut Context<Self>) {
        let (Some(sync), Some(document)) = (self.radiant.sync.as_mut(), self.document.as_ref()) else { return };
        let store = &document.read(cx).store;
        let mut ids: Vec<RecordId> = store.changed_records().collect();
        ids.extend(self.radiant.sent.iter().copied());
        ids.sort_unstable();
        ids.dedup();
        let records: Vec<Owned> = ids.iter().filter_map(|id| owned(store, *id, prime)).collect();
        let refs: Vec<RadiantRecord<'_>> = records
            .iter()
            .map(|o| RadiantRecord {
                id: o.id,
                asset_type: &o.type_name,
                name: &o.name,
                values: &o.values,
                baseline: o.baseline.as_deref(),
                materialized: true,
            })
            .collect();
        let value_of = |id: u64, key: &str| {
            store.unowned_value(RecordId::from_index(usize::try_from(id).unwrap_or(usize::MAX)), key).to_owned()
        };
        sync.changed_with(&refs, &value_of);
        self.radiant.sent.extend(records.iter().map(|o| RecordId::from_index(o.id as usize)));
    }

    /// Sends the changes waiting for their 250 ms now.
    pub(super) fn flush_radiant(&mut self, cx: &mut Context<Self>) {
        self.radiant.timer = None;
        self.send(false, cx);
    }

    /// After a restore: what the replay put back counts as already sent (C# didn't tell Radiant about it).
    pub(super) fn radiant_prime(&mut self, cx: &mut Context<Self>) {
        self.send(true, cx);
    }

    /// GDTs were written: Radiant's database follows (values first, so a reader sees them before the update).
    pub(super) fn radiant_saved(&mut self, cx: &mut Context<Self>) {
        self.flush_radiant(cx);
        if let Some(sync) = &self.radiant.sync {
            sync.saved();
        }
    }

    pub fn radiant_enabled(&self, cx: &App) -> bool {
        settings::snapshot(cx).sync_with_radiant
    }

    /// Tools > Sync changes with Radiant: saved at once (AP-SET-05).
    pub(super) fn toggle_radiant(&mut self, cx: &mut Context<Self>) {
        let on = !settings::snapshot(cx).sync_with_radiant;
        if let Some(s) = settings::get(cx) {
            s.update(cx, |s, _| s.save_now(|u| u.sync_with_radiant = on));
        }
        if let Some(sync) = &self.radiant.sync {
            sync.set_enabled(on);
        }
        cx.notify();
    }
}
