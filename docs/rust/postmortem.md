# Post-mortem: the Apex Rust port (16–17 Oct 2026)

What was built, where the time went, what we got wrong about testing and performance, and how the harness should
work from here on, in maintenance.

## Outcome

- **The port is functionally complete.** Apex runs as a Rust/GPUI app in the Titanium look, with a menu bar. It has:
  - browse and search, editing, save, undo and the session journal;
  - the 3D preview (models, materials, animations, recoil);
  - notetracks, tables, Compare, the stock library, extensions and updates.
- **Parity checklist** (944 rows): 588 done, 334 partial and 22 not started; 13 of those 22 are deliberately not ported. Most partial rows are missing an automated check or need a human check, not a feature.
- **Fixed from 0.4.4:** 54 entries under that heading in `parity.md`. Examples: the Explorer derivation loop, the updater's `..` swap escape, and the misleading image-converter message.
- **Byte-exact where it matters:** the GDT splice, the deffile interpreter, ToolsGfx conversion, shaders, the renderer (max error 0 on the oracle frames), notetrack triggers and source image decoding (1198/1198 against the C#).
- **Size:** 166 commits, ~144k lines of Rust, 1,903 unit tests, ~28k lines of integration tests, 44 Chase scenarios, 6 perf scenarios. titanium-kit took 95 commits alongside.

### Performance: we beat the original

The budgets in `rust/budgets.toml` came from 0.4.4's own test suite, and 0.4.4 never met several of them. Against those budgets, the port is at or under budget almost everywhere:

| Interaction | Rust | Budget | Note |
|---|---|---|---|
| Explorer arrow / expand / filter key | 4–9 ms | 16 ms | |
| Search over 100k assets | 2.6–4 ms | 16 ms | |
| Rank a broad query over 100k assets | 13 ms | 50 ms | |
| Save plan + commit of an 11 MB GDT | ~1 ms | 16 ms | |
| Palette letter (17k assets) | 5–9 ms | 16 ms | |
| Palette opening (after caching) | 6–14 ms | 16 ms | 16–19 ms before caching |
| Weapon open / tab switch / table open | 38–73 ms | 50–200 ms | |

A few frame gates with a weapon editor open still sit at 15–26 ms against a 16 ms target: a keystroke, a number step, a toggle, adding a table column. About 6 ms of that is GPUI laying out the docked preview. They don't feel slow. Chasing them further was the wrong use of time (see below).

## Where the time went

Measured from the transcripts of 84 agents that ran 15 minutes or more, totalling 99 agent-hours of wall time (agents ran in parallel):

| | Share |
|---|---|
| Tool time (builds, tests, waits) | 64% |
| Model time (thinking, writing) | 16% |
| After the agent's first commit (verify, re-verify, land) | **51%** (50 h) |
| Explicit sleep/until waits | 21.8 h |

Verification actions across those agents:

| Action | Count | Avg duration |
|---|---|---|
| `cargo test` | 683 | 67 s |
| Chase checks | 672 | 15 s, or 43–82 s with a build |
| `cargo build`/`check` | 603 | 76 s |
| clippy | 465 | 34 s |
| perf runs | 42 | minutes each |

An earlier audit, part-way through, found 62% of time was model round-trips. The speed rules (batch calls, write whole modules, test narrowly) fixed that, and the time moved into verification instead.

**The longest agents:**
- **Perf gates:** 393 min, 369 of them after its first commit. 40 perf runs, ~4 h waiting. It kept re-measuring gates under a machine loaded 40–100% by other agents' builds, so numbers flapped near budget and invited more runs.
- **Scenario regression pass:** 308 min, ~4 h waiting. Duplicate runners corrupted its passes, and its runner piped through `tee`, so it blocked on apps that scripts left open.
- **Preview proofs:** 173 min.
- **Boot/settings:** 160 min.
- **Table mode:** 151 min.

## What went wrong

1. **"Parity" became "every checklist row has an automated test".** The coordinator (me) set ◐ to mean "not done until tested". That produced whole test-only packages and per-row Chase scenarios for details like 34 px squares, 8×26 px sizing and exact wording. For UI detail, a quick human look is cheaper and more trustworthy.
2. **Targets were numbers where "fast" would have done.** The C# budgets were treated as hard pass/fail, including ones 0.4.4 itself missed. Hours went into the last 1–5 ms of frames nobody can feel.
3. **Every agent verified everything.** Each ran its own Chase pass, the full crate tests and clippy, often several times, on a CPU shared with 5–8 other agents. Builds queued behind each other: 35 rustc processes at once at the peak.
4. **Brittle scenarios.** Scenarios were tied to fixture contents ("the 8th busiest type pill"), generated element ids, pixel coordinates and exact text. When the fixture grew, 13 of 38 failed, 11 of them already failing on older code. A whole agent then went to repairing them.
5. **A shared checkout.** Early on, agents committed with `git commit -- <file>` in one checkout, which swept up other agents' half-finished hunks and broke HEAD several times. Per-agent worktrees fixed that, but each worktree rebuilt GPUI from cold, and the warm-target seed silently failed for hours, because Git Bash mangles robocopy's `/E`.
6. **Bookkeeping friction.** The rule "check the last 5 commits for the audit" kept agents from marking rows after the audit landed. That needed a separate bookkeeping pass.
7. **Safety slip.** A research agent told only "don't change code" launched the dev `Apex.exe` directly. It rewrote the real `%APPDATA%\Apex\ui.json` (the original survived as `ui.json.bak`) and the real session journal. Non-release builds now default to `Apex-dev` folders, so it can't recur.
8. **Model choice.** Too many Opus agents early; most packages were fine on Sonnet, and tests and bookkeeping on Haiku.

## What went right

- **Oracles first** for the data layer: porting against C# console oracles made the byte-exact parts fast and certain.
- **The audit** turned a vague "almost done" into a concrete list. It was harsh, but it found real gaps: the `--mock` settings write, stale image lookups, the derivation loop, missing banners.
- **Chase found real bugs** that unit tests couldn't: the preview hang on "Don't load", Alt+F4 skipping the close confirms, focus loss in chained palettes, the right-click hang in table rows.
- **Per-agent worktrees with a guarded landing** ended the broken-HEAD problem.

## The maintenance harness (proposal)

The goal changes from "prove parity row by row" to **"catch regressions cheaply, and make changes easy"**.

### Tiers

| Tier | What | When | Budget |
|---|---|---|---|
| 0 | `cargo check` + the touched crate's filtered tests | while editing | seconds |
| 1 | `cargo test` for touched crates + clippy on touched files | before each commit | < 2 min |
| 2 | **Smoke**: one short Chase scenario per area (open, edit, save, undo, preview, table, palette), ~10 total | before landing a feature branch | < 5 min |
| 3 | Full scenarios + perf **regression** check + `cargo xtask smoke` on release | nightly or before a release, never per change | unattended |
| H | Human checklist (below) | before a release | 15 min |

**How to test a change:** `cargo xtask check` while you work, `cargo xtask smoke-ui` before landing a feature branch, and leave the rest to `cargo xtask nightly`. The tiers are built and documented in [testing.md](testing.md).

### Rules
- **Unit-test logic and data thoroughly.** It's cheap, fast and stable. Keep the C# oracle tests.
- **UI behaviour gets one smoke scenario per area,** not one per checklist row. Visual and pixel detail is a human check.
- **Scenarios select by stable names** (accessible names and ids set in code), never by generated ids, coordinates or "the Nth" item, and assets by name from `rust/xtask/fake-install/assets.md`.
- **Perf is a regression guard, not a target.** Record a baseline per gate. Fail only on a clear regression (for example median +25% and +5 ms over the baseline, on an idle machine), not on missing a fixed number. Keep a handful of gates: Explorer key, open asset, palette open, edit keystroke, table open, preview open.
- **One integration run per round,** done by one runner, never by every agent. Agents stop at tier 1–2.
- **Never measure perf on a busy machine.** Perf runs only when no builds are running.

### Making changes quickly
- **A shared warm build:** one `C:\scratch\warm-target` refreshed at each landing, seeded with PowerShell `robocopy` (not Git Bash).
- **Worktree per change,** landing with `--ff-only` or a guarded `update-ref`, then re-syncing the main checkout.
- **About five building agents at most** at once; Sonnet by default, Haiku for tests and docs, Opus only for genuinely hard debugging or design.
- **Short briefs** pointing at the shared rules (`common-rules.md`), with "never run Apex.exe directly" in every one.

### Human checklist (before a release)
- **Install and data:**
  - real saves on the real install, then open the result in APE and run a linker build;
  - a startup check on the real install (load waves);
  - a first run without `ui.json`.
- **Windows behaviour:**
  - display scaling at 150% and 200%, moving between monitors, snap layouts;
  - a Radiant `asset://` link bringing the window forward, including from minimised;
  - the mouse side buttons;
  - the real Windows decimal-comma setting.
- **Updates and crashes:** a real update download, install and relaunch; a real fatal crash, then relaunch and restore.
- **Hardware:** audio on a real device.
- **Accessibility:** Narrator over the main flows.

## Known follow-ups
- **Tab order:** the Explorer search-menu button should be a tab stop placed before the search box, as in 0.4.4 (`AssetBrowserView.axaml:38`), not removed from the Tab order.
- **Frame gates:** the docked-preview layout cost (~6 ms per editor frame), and adding a table column building every cell in one frame. Both are optional; neither is felt.
- **Accessibility:** GPUI 0.3.9 has no disabled state for UI Automation; live regions; the remaining field editors' SetValue.
- **Vendored patch:** `rust/vendor/gpui-component` carries a small patch (see its `PATCH.md`). Drop it when upstream exposes menu item rendering.
- **Push:** titanium-kit isn't pushed yet; the user will do that.
