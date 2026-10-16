//! What the xanim editor's notetracks dock reads and drives of the anim's own preview (AP-NOTE-14, -21, -26, -33):
//! the frame, the transport label, the markers of the timeline, and the moves the lanes make.

use ap_audio::NotetrackMarker;
use ap_model::record::RecordId;
use titanium::prelude::*;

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

/// The preview of `record`'s own xanim (made when its tab opened), wherever it shows: compact, docked or popped out.
pub fn anim_pane(record: RecordId, cx: &App) -> Option<Entity<Pane>> {
    let hub = super::hub(cx)?;
    let pane = hub.read(cx).own.get(&record).cloned()?;
    (pane.read(cx).kind == Kind::Anim).then_some(pane)
}

impl Pane {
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
        if a.scrubbing {
            return;
        }
        a.scrubbing = true;
        a.resume_after_scrub |= a.playing;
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
        a.scrubbing = false;
        a.timeline.set_scrubbing(false);
        if std::mem::take(&mut a.resume_after_scrub) {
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
