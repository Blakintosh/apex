//! What the xanim editor's notetracks dock reads and drives of the anim's own preview (AP-NOTE-14, -21, -26, -33):
//! the frame, the transport label, the markers of the timeline, and the moves the lanes make.

use ap_audio::NotetrackMarker;
use ap_model::record::RecordId;
use titanium::prelude::*;

use super::anim::ReviewRange;
use super::pane::Pane;
use super::subjects::Kind;

/// The transport as the dock shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct AnimView {
    pub frame: f64,
    pub last_frame: i32,
    pub playing: bool,
    pub looping: bool,
    pub label: SharedString,
}

/// The xanim tab retains its clip and export cues even while Preview is pinned to a different subject.
pub fn anim_pane(record: RecordId, cx: &App) -> Option<Entity<Pane>> {
    let hub = super::hub(cx)?;
    let pane = hub.read(cx).own.get(&record).cloned()?;
    (pane.read(cx).kind == Kind::Anim).then_some(pane)
}

/// Secondary actions for the timing controls and a row's context menu. The callbacks use
/// the row that opened the menu, even if the playhead has since moved.
pub fn review_menu(pane: &Entity<Pane>, sound: Option<(&str, i32)>, cx: &App) -> Vec<MenuEntry> {
    let (repeat, same) = pane.read(cx).review_options();
    let mut entries = Vec::new();
    if let Some((key, frame)) = sound {
        let (solo, dry) = (pane.downgrade(), pane.downgrade());
        let (one, sample) = (key.to_owned(), key.to_owned());
        entries.push(MenuEntry::item("Play around · Solo this sound", move |_, cx| {
            solo.update(cx, |p, cx| p.review_note(frame, Some(one.clone()), cx)).ok();
        }));
        entries.push(MenuEntry::item("Hear original WAV", move |_, cx| {
            dry.update(cx, |p, cx| p.audition_sample(&sample, true, cx)).ok();
        }));
        entries.push(MenuEntry::Separator);
    }
    let (range, take, fresh) = (pane.downgrade(), pane.downgrade(), pane.downgrade());
    entries.push(MenuEntry::item("Repeat range", move |_, cx| {
        range.update(cx, |p, cx| p.set_review_options(!repeat, same, cx)).ok();
    }).checked(repeat));
    entries.push(MenuEntry::item("Keep the same take", move |_, cx| {
        take.update(cx, |p, cx| p.set_review_options(repeat, !same, cx)).ok();
    }).checked(same));
    if same {
        entries.push(MenuEntry::item("Pick a fresh take next time", move |_, cx| {
            fresh.update(cx, |p, cx| p.fresh_take(cx)).ok();
        }));
    }
    entries
}

impl Pane {
    pub fn highlight_note(&mut self, key: Option<String>, cx: &mut Context<Self>) {
        if self.highlighted_note != key {
            self.highlighted_note = key;
            cx.notify();
        }
    }

    /// A retained, hidden clip has no render clock ticks. It mustn't start playback or sound.
    pub(super) fn transport_visible(&self, cx: &Context<Self>) -> bool {
        self.hub.upgrade().is_some_and(|hub| {
            let h = hub.read(cx);
            !h.off && h.current.as_ref().is_some_and(|p| p.entity_id() == cx.entity().entity_id())
        })
    }

    /// Run the same transport as Play, with a temporary range and a silent return to the event.
    pub fn play_around(&mut self, frame: i32, cx: &mut Context<Self>) {
        self.review_note(frame, None, cx);
    }

    fn review_note(&mut self, frame: i32, solo: Option<String>, cx: &mut Context<Self>) {
        if !self.transport_visible(cx) {
            return;
        }
        let Some(range) = self.anim.as_ref().and_then(|a| ReviewRange::around(frame, a.last_frame, a.duration)) else { return };
        self.set_playing(false, cx);
        if let Some(a) = &mut self.anim {
            a.timeline.set_repeat_take(a.repeat_take);
            a.timeline.set_solo(solo);
            a.review = Some(range);
        }
        self.set_playing(true, cx);
    }

    fn review_options(&self) -> (bool, bool) {
        self.anim.as_ref().map_or((false, false), |a| (a.repeat_range, a.repeat_take))
    }

    fn set_review_options(&mut self, repeat_range: bool, repeat_take: bool, cx: &mut Context<Self>) {
        if let Some(a) = &mut self.anim {
            a.repeat_range = repeat_range;
            a.repeat_take = repeat_take;
            a.timeline.set_repeat_take(repeat_take && (!a.playing || a.review.is_some()));
            cx.notify();
        }
    }

    /// Audition just this action, independently of other actions at the same frame.
    pub fn audition_note(&mut self, key: &str, cx: &mut Context<Self>) {
        self.audition_sample(key, false, cx);
    }

    fn audition_sample(&mut self, key: &str, dry: bool, cx: &mut Context<Self>) {
        if !self.transport_visible(cx) {
            return;
        }
        self.set_playing(false, cx);
        if let Some(a) = &mut self.anim {
            a.timeline.silence();
            a.timeline.set_repeat_take(a.repeat_take);
            if dry {
                a.timeline.audition_dry(key);
            } else {
                a.timeline.audition(key);
            }
            cx.notify();
        }
    }

    /// Keep the result out of the marker collection: audio feedback mustn't invalidate
    /// the event list or interrupt an in-progress field edit.
    pub fn sound_details(&self, key: &str) -> Option<String> {
        use ap_audio::timeline::SoundOutcome;
        let timeline = &self.anim.as_ref()?.timeline;
        let marker = timeline.markers().iter().find(|m| m.id.as_deref() == Some(key))?;
        use ap_audio::SoundState;
        match marker.sound_state {
            SoundState::UnknownAlias => return Some("Unknown alias · no matching name in share/raw/sound/aliases".into()),
            SoundState::NoRawFile => return Some("Missing WAV · no raw file in sound_assets".into()),
            SoundState::Undecodable => return Some("Cannot decode file · preview supports PCM and float WAV".into()),
            SoundState::Pending => return Some("Looking up alias…".into()),
            SoundState::None => return None,
            SoundState::Playable => {}
        }
        match timeline.last_outcome(key) {
            Some(SoundOutcome::Started(take)) => Some(take.describe()),
            Some(SoundOutcome::SkippedByChance { chance, .. }) => Some(format!("Skipped this time · {:.0}% chance to play", chance * 100.)),
            _ => marker.variants.first().map(|v| v.describe()),
        }
    }

    fn fresh_take(&mut self, cx: &mut Context<Self>) {
        if let Some(a) = &mut self.anim {
            a.timeline.fresh_take();
            cx.notify();
        }
    }

    /// Move only the pose during a retime. The editor commits the note once on release.
    pub fn retime_preview(&mut self, frame: i32, cx: &mut Context<Self>) {
        self.set_playing(false, cx);
        let Some(a) = &mut self.anim else { return };
        a.park(frame);
        if let Some(v) = &self.view {
            v.handle.request_redraw();
        }
        cx.notify();
    }

    /// The transport, once a clip is loaded.
    pub fn anim_view(&self) -> Option<AnimView> {
        let a = self.anim.as_ref()?;
        Some(AnimView {
            frame: a.frame,
            last_frame: a.last_frame,
            playing: a.playing,
            looping: self.shared.borrow().session.looping,
            label: a.label.clone(),
        })
    }

    /// The timeline's markers (exported and the entry's), by frame; `None` before a clip loads.
    pub fn note_markers(&self) -> Option<&[NotetrackMarker]> {
        self.anim.as_ref().filter(|a| a.last_frame > 0).map(|a| a.timeline.markers())
    }

    /// The xanim's own notetracks (name, frame), once a clip is loaded.
    pub fn export_notes(&self) -> &[(String, i32)] {
        self.anim.as_ref().map_or(&[], |a| a.export_notes.as_slice())
    }

    /// A marker clicked on the lanes, or a note reached from the keyboard: the playhead on its frame, paused.
    pub fn seek_paused(&mut self, frame: i32, cx: &mut Context<Self>) {
        let Some(a) = &self.anim else { return };
        let to = f64::from(frame.min(a.last_frame).max(0));
        self.set_playing(false, cx);
        self.move_to(to, cx);
    }

    /// A press on the lanes that scrubs began: playback pauses for it (resumed by [`Pane::end_scrub`]).
    pub fn begin_scrub(&mut self, cx: &mut Context<Self>) {
        let Some(a) = &mut self.anim else { return };
        if !a.scrub_begin() {
            return;
        }
        a.timeline.scrub_pressed();
        a.timeline.set_scrubbing(true);
        self.set_playing(false, cx);
    }

    /// The scrub moved the playhead (sounds play as a drag).
    pub fn scrub_to(&mut self, frame: f64, cx: &mut Context<Self>) {
        self.move_to(frame, cx);
    }

    pub fn end_scrub(&mut self, cx: &mut Context<Self>) {
        let Some(a) = &mut self.anim else { return };
        if !a.scrubbing {
            return;
        }
        a.timeline.set_scrubbing(false);
        if a.scrub_end() {
            self.set_playing(true, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use ap_audio::{NotetrackSource, NotetrackTimeline, SeededChooser};

    struct Silent;
    impl ap_audio::NotetrackAudio for Silent {
        fn play(&self, _: &std::path::Path, _: f32) {}
        fn stop_all(&self) {}
    }

    #[test]
    fn ap_note_33_a_notetrack_edit_rebuilds_the_markers_on_the_same_clip_and_frame() {
        let mut t = NotetrackTimeline::new(Box::new(Silent), Box::new(SeededChooser::new(1)));
        t.load(vec![NotetrackMarker::new(3, "fire", NotetrackSource::Export)], 30, false, 0.);
        t.frame_changed(12., false);
        let mut edited = vec![NotetrackMarker::new(3, "fire", NotetrackSource::Export)];
        let mut note = NotetrackMarker::new(7, "Note 1", NotetrackSource::Gdt);
        note.action = Some("Sound".into());
        edited.push(note);
        t.reload(edited, false);
        assert_eq!(t.last_frame_index(), 30);
        assert_eq!(t.markers().len(), 2);
        // Still standing on frame 12: moving on to 13 plays nothing the reload put behind it.
        assert!(t.frame_changed(13., false).is_empty());
    }

    use super::NotetrackMarker;
}
