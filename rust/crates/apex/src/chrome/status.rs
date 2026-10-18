//! The status line's rules (AP-SHELL-10): routine news clears itself after 6 s; a progress line stays until the next
//! line replaces it, and saying the same progress again keeps it pinned; an error banner ends a progress line.
//! (0.4.4: `MainViewModel.Status`, `ShowProgress`, `ClearProgress`.)

use titanium::prelude::*;

/// How long routine news stays.
pub const NEWS_SECONDS: u64 = 6;

/// What the clearing timer does after a line changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Timer {
    /// Nothing changed: leave the timer as it is.
    Keep,
    /// Start it afresh: this line goes after [`NEWS_SECONDS`].
    Start,
    /// Stop it: the line stays (a progress line), or there is no line.
    Stop,
}

#[derive(Default, Debug)]
pub struct StatusLine {
    text: Option<SharedString>,
    progress: bool,
}

impl StatusLine {
    /// The line now, if there is one (the install summary shows otherwise).
    pub fn text(&self) -> Option<&SharedString> {
        self.text.as_ref()
    }

    #[cfg(test)]
    pub fn is_progress(&self) -> bool {
        self.progress
    }

    /// Routine news ("Renamed a to b"). The same words again change nothing.
    pub fn news(&mut self, text: SharedString) -> Timer {
        if self.text.as_ref() == Some(&text) {
            return Timer::Keep;
        }
        self.progress = false;
        if text.is_empty() {
            self.text = None;
            return Timer::Stop;
        }
        self.text = Some(text);
        Timer::Start
    }

    /// Work still running ("Saving…"): it stays until the next line. The same words again keep it pinned, even if it
    /// was news that was about to clear.
    pub fn progress(&mut self, text: SharedString) -> Timer {
        if self.text.as_ref() == Some(&text) {
            self.progress = true;
            return Timer::Stop;
        }
        self.progress = true;
        self.text = Some(text);
        Timer::Stop
    }

    /// The work a progress line was about ended without news of its own (a banner says it): the line goes.
    pub fn clear_progress(&mut self) -> Timer {
        if self.progress {
            self.progress = false;
            self.text = None;
            return Timer::Stop;
        }
        Timer::Keep
    }

    /// The 6 s timer fired.
    pub fn expire(&mut self) {
        self.progress = false;
        self.text = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(t: &str) -> SharedString {
        t.to_owned().into()
    }

    #[test]
    fn ap_shell_10_routine_news_starts_the_six_second_clear() {
        let mut line = StatusLine::default();
        assert_eq!(line.news(s("Renamed a to b")), Timer::Start);
        assert_eq!(line.text().map(AsRef::as_ref), Some("Renamed a to b"));
        assert_eq!(NEWS_SECONDS, 6);
        line.expire();
        assert!(line.text().is_none());
        // Gone, the same words are news again.
        assert_eq!(line.news(s("Renamed a to b")), Timer::Start);
    }

    #[test]
    fn ap_shell_10_a_progress_line_stays_until_the_next_line_replaces_it() {
        let mut line = StatusLine::default();
        assert_eq!(line.progress(s("Saving…")), Timer::Stop);
        assert!(line.is_progress());
        assert_eq!(line.news(s("Saved 2 files")), Timer::Start);
        assert!(!line.is_progress());
        assert_eq!(line.text().map(AsRef::as_ref), Some("Saved 2 files"));
    }

    #[test]
    fn ap_shell_10_the_same_progress_again_keeps_it_pinned() {
        let mut line = StatusLine::default();
        // News that was about to clear becomes the pinned progress line when the work says the same words.
        assert_eq!(line.news(s("Saving…")), Timer::Start);
        assert_eq!(line.progress(s("Saving…")), Timer::Stop);
        assert!(line.is_progress());
        assert_eq!(line.progress(s("Saving…")), Timer::Stop);
    }

    #[test]
    fn ap_shell_10_an_error_banner_clears_a_progress_line_but_not_news() {
        let mut line = StatusLine::default();
        line.progress(s("Saving…"));
        assert_eq!(line.clear_progress(), Timer::Stop);
        assert!(line.text().is_none());
        line.news(s("Discarded 1 change"));
        assert_eq!(line.clear_progress(), Timer::Keep);
        assert!(line.text().is_some());
    }
}
