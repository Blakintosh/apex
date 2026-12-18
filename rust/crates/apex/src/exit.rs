//! The exit sequence (AP-BOOT-21), in 0.4.4's order (`App.axaml.cs` `desktop.Exit`, `MainViewModel.Dispose`): the link
//! listener stops, the preview simulators close, settings go to disk, the session journal is flushed and closed with
//! `bye`, the watcher stops, the stock library is disposed, idle preview devices are released, and last the updater
//! runs its `OnExit` (Install on close, or the new version after Install now). One quit observer runs it; each step is
//! guarded so a failing one doesn't skip the rest.

use titanium::prelude::*;

use crate::workbench::Workbench;

/// One step of the way out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    StopLinks,
    CloseSims,
    FlushSettings,
    CloseJournal,
    StopWatcher,
    DisposeStock,
    ReleaseDevices,
    UpdaterExit,
}

/// The order, as the C# does it.
pub const ORDER: [Step; 8] = [
    Step::StopLinks,
    Step::CloseSims,
    Step::FlushSettings,
    Step::CloseJournal,
    Step::StopWatcher,
    Step::DisposeStock,
    Step::ReleaseDevices,
    Step::UpdaterExit,
];

/// Runs each step in order through `each`; a step that panics in a way Apex recovers from doesn't stop the next.
pub fn run(mut each: impl FnMut(Step)) {
    for step in ORDER {
        crate::chrome::crash::guarded(|| each(step)).ok();
    }
}

/// Registers the sequence to run when the app quits.
pub fn install(bench: Entity<Workbench>, cx: &mut App) {
    cx.on_app_quit(move |cx: &mut App| {
        run(|step| perform(step, &bench, cx));
        async {}
    })
    .detach();
}

fn perform(step: Step, bench: &Entity<Workbench>, cx: &mut App) {
    let persist = bench.read(cx).persist.clone();
    match step {
        Step::StopLinks => {
            if cx.has_global::<crate::links::LinkHold>() {
                cx.global_mut::<crate::links::LinkHold>().0.stop();
            }
        }
        Step::CloseSims => {
            if let Some(hub) = crate::preview::hub(cx) {
                hub.update(cx, |h, _| h.exit());
            }
        }
        Step::FlushSettings => persist.update(cx, |p, cx| p.exit_settings(cx)),
        Step::CloseJournal => persist.update(cx, |p, cx| p.exit_journal(cx)),
        Step::StopWatcher => persist.update(cx, |p, _| p.exit_watcher()),
        Step::DisposeStock => {
            if let Some(stock) = crate::stock::Stock::get(cx) {
                stock.read(cx).library.close();
            }
        }
        Step::ReleaseDevices => {
            if let Some(host) = viewport::ViewportHost::global(cx) {
                host.shutdown();
            }
        }
        Step::UpdaterExit => {
            let updates = bench.read(cx).chrome.updates.clone();
            updates.update(cx, |u, _| u.exit());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ap_boot_21_the_exit_follows_the_csharp_order() {
        let mut seen = Vec::new();
        run(|s| seen.push(s));
        assert_eq!(
            seen,
            [
                Step::StopLinks,
                Step::CloseSims,
                Step::FlushSettings,
                Step::CloseJournal,
                Step::StopWatcher,
                Step::DisposeStock,
                Step::ReleaseDevices,
                Step::UpdaterExit
            ]
        );
    }

    #[test]
    #[allow(clippy::panic, reason = "a step fails on purpose")]
    fn ap_boot_21_a_failing_step_does_not_skip_the_rest() {
        let mut seen = Vec::new();
        run(|s| {
            seen.push(s);
            assert!(s != Step::FlushSettings, "settings failed");
        });
        assert_eq!(seen.len(), ORDER.len());
        assert_eq!(seen.last(), Some(&Step::UpdaterExit));
    }
}
