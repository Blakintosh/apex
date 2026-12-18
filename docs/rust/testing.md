# Testing Apex

How to check a change, in tiers. The aim is to catch regressions cheaply and keep iteration fast. All commands run from
`rust/`; `APEX_TEST_BO3` must point at a Black Ops III install (read only) for anything that launches the app.

## The tiers

| Tier | Command | What it does | Run it | Takes |
|---|---|---|---|---|
| 0 | `cargo check -p <crate>`, `cargo test -p <crate> <filter>` | The crate you are editing, the tests you touched | while editing | seconds |
| 1 | `cargo xtask check [--since REF]` | `cargo test` and `cargo clippy --all-targets -D warnings` on the crates changed since the base (default: the merge-base with `main`, plus uncommitted and untracked files), from `git diff --name-only`. Prints one summary line | before each commit | seconds to 2 min |
| 2 | `cargo xtask smoke-ui` | The 10 Chase scenarios in `rust/scenarios/smoke/`, one per area (and one that fails if any pane moves during load), on one debug build and one fixture template; PASS/FAIL each | before landing a feature branch | ~5 min |
| 3 | `cargo xtask perf` | Five gates against `rust/perf/baseline.toml` (release build). Fails only on a regression: median over baseline x 1.25 AND over baseline + 5 ms | after a change to a hot path; nightly | ~3 min plus a release build |
| 3 | `cargo xtask nightly` | `cargo test --workspace`, then the extended scenarios (one `run-all.sh`), then `perf`, then the release `smoke`, strictly in that order. One report: `<target>/nightly-report.md` (`--out FILE`) | nightly or before a release, unattended; never per change | ~30 min |
| - | `cargo xtask smoke` | The release smoke (`scenarios/smoke/smoke.chase`): window up, install loads, an xanim opens, it plays, no crash logs | in `nightly`, or by hand on a release build | ~1 min |
| H | Pre-release manual checklist (below) | Real install, Windows behaviour, updates, hardware, accessibility | before a release | 15 min |

Tier 1 runs only the crates the diff touches, not their dependents. A change to `rust/Cargo.toml`, `Cargo.lock` or
`rust-toolchain.toml` touches every crate. Agents stop at tier 1-2; tier 3 is run by one person or the nightly, once
per round.

## Rules

1. **Scenarios select by stable names.** An accessible name (`role:row "Non Stowed Weapon"`, `role:tab "ar_an94_zm"`) or
   an id set in code (`#note-lanes`, `#title-undo`). Never a generated id (`#toggle-27`, the Nth item), a pixel
   coordinate, or "the busiest type pill". Assets come by name from `rust/xtask/fake-install/assets.md`, so a growing
   fixture does not move them. The few that still carry an id from code say so in a comment.
2. **UI detail is a human check.** Sizes, spacing, colours, exact wording, animation: look at it. Do not write a
   scenario for a 34 px square.
3. **Keep UI scenarios focused.** Logic and data get unit tests (cheap, stable, including byte-exact golden tests); the
   UI gets one smoke scenario per area rather than testing micro-layout details.
4. **One integration run per round.** One runner (`nightly`, or one person's `smoke-ui`) runs the scenarios and perf.
   Agents do not each run the whole suite, and never run perf on a busy machine.
5. **Never run `Apex.exe` directly.** Apex runs only through Chase with `rust/chase.toml`, which gives it a scratch
   fixture with every data folder inside it.

## Builds: what never changes

GPUI and the rest of the dependency tree are fixed inputs. They are compiled once, into one folder, and reused by
every checkout, worktree and agent. On 2026-10-18 per-agent target folders compiled GPUI about fifteen times at once,
filled the disk and pegged the CPU; these rules stop that.

1. **One build folder: `J:\cargo-target`.** It is set once, outside every repo, in `J:\Github\.cargo\config.toml`
   (`[build] build-dir`), and applies to Apex, Blackbird, titanium-kit and every worktree under `J:\Github`. It holds
   every intermediate artifact, so the dependencies are compiled there once. Each workspace's own `target/` keeps only
   its final binaries, Chase's fixture and the logs (about 1 GB), so two apps' `chase.exe` never overwrite each other.
   (A shared `target-dir` did exactly that: each app's build replaced the other's running Chase.) xtask, Chase,
   `run-all.sh` and Blackbird's fake install ask cargo where `target/` is (`cargo metadata` → `target_directory`).
2. **Never point a build anywhere else.** No `CARGO_TARGET_DIR`, no `--target-dir`, no copied or "warm" target
   folders, no per-agent build folders, and no build or scratch folders outside the repo or worktree
   (no `C:\scratch`).
3. **Dependencies do not change during feature work.** Don't edit dependency versions or features in any
   `Cargo.toml`, run `cargo update`, change a `[profile]`, or set `RUSTFLAGS`: each of these recompiles GPUI. The one
   exception is the titanium-kit `rev` bump, made by whoever lands kit changes, once per round. Edits to the kit
   itself are fine: through the `paths` override they rebuild `titanium` and the crates above it, not GPUI.
4. **Build with the standard commands only.** `cargo xtask check`, `cargo xtask smoke-ui`, and Chase's build
   (`cargo build -p apex -p chase --features apex/chase`). No ad-hoc `--release` or `--features` builds: a release
   build compiles GPUI again in the release profile, so leave release builds to `cargo xtask release`, `perf` and
   `nightly`.
5. **Expected GPUI copies, and no more:** one dev build for Apex and one for Blackbird (they enable different GPUI
   features, and Apex patches `gpui_platform_windows`), plus one release build when shipping or measuring. Old hashes pile
   up as dependencies move; `cargo clean` in any workspace empties the shared folder when it gets big.
6. **Cargo's lock is the queue.** A second build waits for the first instead of compiling the same crates in
   parallel. At most two agents that build run at once; read-only agents don't build.
7. **Leave nothing running or lying around.** End every Chase session with `chase quit`. A finished agent's worktree
   is removed once its branch lands, and unfinished work goes to a `wip/` branch, not a stray folder.

## Scenarios

- `rust/scenarios/smoke/` holds the tier-2 set: `ap-brw-explorer-flows` (open and Explorer), `ap-undo-wiring` (edit and
  undo), `ap-save-flows`, `ap-prev-dock` (preview), `ap-pal-palette`, `ap-note-smoke`
  (notetracks), `ap-cmp-compare`, `ap-win-08-escape` (dialogs and Esc), `ap-shell-layout`, `ap-shell-no-shift` (nothing
  moves while the install loads or an asset opens). `smoke.chase` beside them is
  the release smoke and has its own `chase.toml`.
- `rust/scenarios/extended/` holds every other per-area scenario, kept, run by nightly
  (`scenarios/run-all.sh --only extended`). If one fails and is not about the change in hand, fix its selectors rather
  than adding a new scenario.
- `rust/scenarios/to/` are the "get me to this screen" scenarios `chase hot` uses.
- A new feature gets, at most, a step or two added to the smoke scenario of its area. Anything more goes to `extended/`
  and only if a unit test cannot reach it.

Details and the file-by-file table are in [`rust/scenarios/README.md`](../../rust/scenarios/README.md).

## Perf

- The gates (`rust/perf/*.chase`): Explorer key (`g_explorer_key`), open asset, palette open, edit keystroke,
  preview open. The other perf scenarios are in `rust/perf/extended/`; `cargo xtask perf --extended` runs them and only
  reports, against `budgets.toml`.
- `rust/perf/baseline.toml` holds each gate's median on this machine. After a change that is meant to move a gate, or on
  a new machine, re-record on an idle machine: `cargo xtask perf --record` (it refuses to write if a gate did not
  measure). Commit the file with the change.
- `rust/budgets.toml` holds reference target budgets for `--extended`. It is not a pass/fail gate: regressions are
  checked against `rust/perf/baseline.toml`.
- The run refuses on a busy machine: CPU over 30% (sampled for about 2 s), or another `cargo`, `rustc`, `clippy` or
  linker process running. `--allow-busy` runs anyway with a loud warning; never record a baseline that way.
- How it works without touching Chase: before each run xtask writes `rust/perf/.limits.toml` (git-ignored; the file
  `chase.toml` `[perf]` names) with each gate's limit and a huge p95 slack, so only the median decides. Run Chase's perf
  through xtask.

## Launch timing

Two tools say where a launch's time goes; neither is a gate.

- `APEX_BOOT_LOG=<file>` makes Apex append its launch timeline to that file, one `<ms since start>\t<event>` line per
  point (`crate::clock::mark`): the app running, the window open, the install found, the snapshot checked, the store
  built, assets open, the journal read, the tabs open, the preview's data loaded, each preview asked for and prepared.
  Chase passes the variable through, so `chase launch app` on the scratch fixture gives the timeline of a real launch.
- `cargo run --release -p ap-files --example boot_bench -- <Black Ops III folder> [runs]` times the install load
  outside the app, read only: the full load as `workbench/loading.rs` runs it, each stage alone with
  `BOOT_BENCH_BREAKDOWN=1`, and a launch from the install's snapshot (`ap_files::snapshot`) with
  `BOOT_BENCH_SNAPSHOT=1`, which also checks that the snapshot gives the store what a full load gives it.

A launch after the first starts from the snapshot of the install's index in Apex's data folder (`index\<hash>.bin`
under the settings or local data folder). `APEX_NO_INDEX_SNAPSHOT=1` makes every launch read the install in full, to
compare the two or to rule the snapshot out.

## Pre-release manual checklist

- **Install and data:** save real GDTs and `.gdtx` sidecars on a real BO3 install, open the result in APE, and run a
  linker build; check cold-start load waves and a fresh first run with no `ui.json`.
- **Windows behaviour:** 150% and 200% display scaling plus Text size (`100%–150%`), moving between monitors and Snap
  layouts, Radiant `asset://` links bringing Apex forward (including from minimised), mouse side buttons, and the
  Windows decimal-comma locale setting.
- **Updates and crashes:** real update download, install and relaunch; forced fatal crash, then relaunch and session
  restore.
- **Hardware and accessibility:** notetrack and stock sound playback on a real audio device; Narrator over the main
  flows.
