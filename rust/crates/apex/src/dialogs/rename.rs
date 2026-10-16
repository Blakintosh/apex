//! Rename (F2) (AP-BRW-38): the new name is sanitised as typed, a name that exists or that extension data still holds
//! says so, and before it goes ahead the dialog says what renaming will touch, from a scan of every GDT that runs
//! while the dialog is open. Enter pressed before the scan lands renames the moment it does.

use ap_gdt::edits::eq_ignore_case;
use ap_model::record::RecordId;
use ap_model::store::sanitize_identifier;
use titanium::prelude::*;

use super::refs::ReferenceCheck;
use crate::document::Document;
use crate::workbench::Workbench;

const HINT: &str = "Lowercase letters, digits and underscores. A space types an underscore.";

/// What the scan found, in the dialog's words.
pub fn reference_note(referrers: &[String]) -> String {
    match referrers {
        [] => "Nothing references this asset.".to_owned(),
        [one] => format!("{one} references it and will be updated to the new name."),
        many => format!(
            "{} assets reference it and will be updated to the new name.",
            ap_model::query::group_thousands(many.len())
        ),
    }
}

struct RenameDialog {
    id: RecordId,
    old: String,
    name: Entity<TextInput>,
    error: Option<SharedString>,
    note: SharedString,
    refs: Option<Vec<RecordId>>,
    check: Option<ReferenceCheck>,
    commit_when_checked: bool,
    /// The name an orphan's extension data already has that Enter was pressed on once: a second Enter replaces it.
    replace_orphan_of: Option<String>,
    document: Entity<Document>,
    bench: WeakEntity<Workbench>,
    _sub: Subscription,
}

impl RenameDialog {
    fn new(
        id: RecordId,
        document: Entity<Document>,
        bench: WeakEntity<Workbench>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let old = document.read(cx).store.record(id).name().to_owned();
        let name = cx.new(|cx| {
            let mut input = text_input("New name", window, cx);
            input.set_value(old.clone(), window, cx);
            input
        });
        let sub = cx.subscribe_in(&name, window, |this: &mut Self, _, event: &TextInputEvent, window, cx| {
            if matches!(event, TextInputEvent::Change) {
                this.typed(window, cx);
            }
        });
        let job = document.read(cx).store.reference_job(&old, Some(id));
        let check = ReferenceCheck::start(
            job,
            window,
            cx,
            |this: &mut Self, window, cx| {
                if this.refs.is_none() {
                    this.note = "Checking references…".into();
                    window.refresh();
                    cx.notify();
                }
            },
            |this: &mut Self, found, window, cx| {
                let names: Vec<String> = {
                    let store = &this.document.read(cx).store;
                    found.iter().take(2).map(|&r| store.record(r).name().to_owned()).collect()
                };
                this.note = if found.len() <= 1 {
                    reference_note(&names)
                } else {
                    reference_note(&vec![String::new(); found.len()])
                }
                .into();
                this.refs = Some(found);
                this.check = None;
                if this.commit_when_checked {
                    this.commit(window, cx);
                }
                window.refresh();
                cx.notify();
            },
        );
        RenameDialog {
            id,
            old,
            name,
            error: None,
            note: SharedString::default(),
            refs: None,
            check: Some(check),
            commit_when_checked: false,
            replace_orphan_of: None,
            document,
            bench,
            _sub: sub,
        }
    }

    fn typed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.name.read(cx).value().to_string();
        let clean = sanitize_identifier(&typed, false);
        if clean != typed {
            self.name.update(cx, |i, cx| i.set_value(clean, window, cx));
        }
        self.error = None;
        self.replace_orphan_of = None;
        window.refresh();
        cx.notify();
    }

    /// Enter or Rename: checks the name the way C# does, then renames (or says why not and stays open).
    fn commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let new = self.name.read(cx).value().trim().to_owned();
        let fail = |this: &mut Self, text: String, window: &mut Window, cx: &mut Context<Self>| {
            this.error = Some(text.into());
            window.refresh();
            cx.notify();
        };
        if new.is_empty() {
            return fail(self, "Type a name.".into(), window, cx);
        }
        if eq_ignore_case(&new, &self.old) {
            titanium::overlay::close_dialog(window, cx);
            return;
        }
        let store = &self.document.read(cx).store;
        if store.find(&new).is_some() {
            return fail(self, format!("{new} already exists."), window, cx);
        }
        // Extension data left under the name by an asset renamed or deleted outside Apex: the asset would read it as
        // its own, so say so once; Enter again takes the name and replaces that data.
        if let Some(file) = store.orphan_block_file(&new)
            && self.replace_orphan_of.as_deref().is_none_or(|n| !eq_ignore_case(n, &new))
        {
            self.replace_orphan_of = Some(new.clone());
            let text = format!(
                "{file} has extension data named {new} that belongs to no asset. Press Enter again to rename; this asset's own data replaces it."
            );
            return fail(self, text, window, cx);
        }
        let Some(refs) = self.refs.clone() else {
            // Enter pressed while the scan is still reading: rename the moment it lands.
            self.commit_when_checked = true;
            self.note = "Checking references…".into();
            window.refresh();
            cx.notify();
            return;
        };
        self.check = None;
        titanium::overlay::close_dialog(window, cx);
        let id = self.id;
        self.bench.update(cx, |b, cx| b.apply_rename(id, new, refs, window, cx)).ok();
    }
}

impl Workbench {
    /// Rename… (F2) on `id`.
    pub(crate) fn open_rename(&mut self, id: RecordId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(document) = self.document.clone() else { return };
        if titanium::overlay::is_dialog_open(window, cx) || !document.read(cx).store.record(id).is_live() {
            return;
        }
        let bench = cx.weak_entity();
        let back = cx.entity();
        let state = cx.new(|cx| RenameDialog::new(id, document, bench, window, cx));
        let input = state.read(cx).name.clone();
        window.defer(cx, move |window, cx| {
            input.update(cx, |i, cx| {
                i.focus(window, cx);
                i.select_all(window, cx);
            })
        });
        titanium::overlay::open_dialog(window, cx, move |_, cx| {
            let s = state.read(cx);
            let body = vstack().gap(Space::S3).child(text(Text::Body, HINT).fg(Fg::Muted)).child(
                Field::new("New name", TextField::new(&s.name).mono()).error(s.error.clone()).hint(s.note.clone()),
            );
            let state = state.clone();
            DialogSpec::new("Rename asset", body, Verb::new("Rename"), move |window, cx| {
                state.update(cx, |s, cx| s.commit(window, cx));
            })
            .on_close(super::refocus(&back))
        });
    }

    /// The rename the dialog confirmed, with the referrers its scan found in GDTs nobody has opened.
    fn apply_rename(
        &mut self,
        id: RecordId,
        new: String,
        scanned: Vec<RecordId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.edit(cx, |s| s.rename(id, &new, &scanned)) {
            Some(Ok(report)) => {
                self.follow_store(cx);
                self.set_note(report.status().into(), cx);
            }
            Some(Err(e)) => self.alert("Can't rename", e.to_string(), window, cx),
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ap_brw_38_the_reference_note_says_what_renaming_will_touch() {
        assert_eq!(reference_note(&[]), "Nothing references this asset.");
        assert_eq!(reference_note(&["gun_up".into()]), "gun_up references it and will be updated to the new name.");
        let many = vec![String::new(); 1204];
        assert_eq!(reference_note(&many), "1,204 assets reference it and will be updated to the new name.");
    }
}
