# Feature gaps: Rust port triage

Triage of every ◐ and ☐ row in `docs/rust/parity.md` (356 rows: 334 ◐, 22 ☐), 18 Oct 2026. Each row is in exactly one
bucket. The Left note decided it; the row text decided the DESIGN and BLOCKED calls.

## Counts

| Bucket  | Rows | Meaning |
|---------|-----:|---------|
| FEATURE |   23 | The Left note names behaviour the user would notice is missing or different from 0.4.4 |
| TEST    |  257 | The code exists; an automated test, Chase scenario, golden or perf check is missing |
| HUMAN   |   37 | Needs a person, real hardware, the real install or a real Radiant/save/update/audio run |
| DESIGN  |   20 | Recorded in Decisions or marked "not ported by design", or the C# test runner |
| BLOCKED |    2 | Needs a GPUI platform capability that doesn't exist (aria-disabled, live regions) |
| **Total** | **356** | |

## How rows were sorted

- A row with a human check and nothing automated left went to HUMAN. A mixed row went to the bucket of the bigger
  missing piece.
- Kit limits (Titanium kit, not GPUI) that the port could add are FEATURE, not BLOCKED.
- DESIGN includes the C# test-runner rows (AP-SHOTS-04 to -08, -15 to -17). They say "not ported" rather than "not
  ported by design", but they describe tooling the Rust port doesn't replicate.
- AP-SHELL-03, -04, -05 and -13 are DESIGN because the Decisions section records the window-chrome change (AP-SHELL-03
  is the Mica decision).

## Worth a second look

- **AP-SHELL-12 (BLOCKED):** inferred from AP-WIN-05, which says live regions are not set. The row itself only says
  "no live-region check".
- **AP-BOOT-09 (HUMAN):** the Left note says an unwrapped panic still ends the app. That is a behaviour gap, but the
  Left note asks for a forced-panic check, so it sits in HUMAN.
- **AP-EDT-06 and AP-SHELL-29 (FEATURE):** "still fire" is read as a behaviour difference from 0.4.4. The Left notes
  only say the blocking is untested.
- **TEST rows that may be FEATURE:** AP-THEME-09 (chip colour token differs in Light), AP-PROP-24 (32 px vs 30 px part
  rows), AP-LIB-08 (shipped asset loses extension sections), AP-DATA-13 (string pooling not done, no visible effect),
  AP-BRW-23 (Left note is terse), AP-PREV-17 (line width), AP-EDT-23 (mark timing only).
- **AP-TBL-31 and AP-NOTE-35 (TEST):** both are over or at the 16 ms budget. They need a perf gate, not a feature.

## FEATURE gaps

Re-audited against the code on 18 Oct 2026. Of the 40 rows first listed, 14 were already done (stale Left notes) and 4
were fixed here; the rest below are real. "Kit" means the fix is in titanium-kit, not Apex.

Done or fixed, no longer FEATURE (parity.md carries the notes; rows left ◐ only lack an automated check):
AP-EXT-10, AP-CMD-45, AP-CMD-01, AP-CMD-43, AP-CMD-44, AP-CMD-24, AP-CMD-23, AP-SHELL-38, AP-SHELL-36, AP-EDT-46,
AP-BRW-09, AP-UPD-09, AP-LINE-12 (already there); AP-CMD-41, AP-CMD-31, AP-SHELL-29, AP-EDT-06 (fixed).

### Remaining

Closed on 18 Oct 2026 (parity.md carries the notes): AP-PROP-10 (text, reference, choice SetValue), AP-TBL-34, AP-SHELL-09,
AP-SHELL-14, AP-EDT-24 (stale note), AP-EDT-27, AP-PROP-31, AP-MTX-05, AP-PREV-35, AP-PREV-51, AP-PREV-55, AP-UPD-10.

Still open:

- AP-LINE-10: table tag cells are plain text, no suggestions (a cell has no model to suggest from). (low)
- AP-SHELL-21: Explorer and splitters stay enabled without an install. (low)
- AP-SHELL-28: preview resize grip at the corner, not over the splitter strip (8 px; the grip lives inside the preview card). (low)
- AP-MTX-06: long square text is clipped from the front with no ellipsis (GPUI has no prefix ellipsis). (low)
- AP-PREV-63: stepping while minimised not ported (GPUI reports no minimised state). (low)
- AP-DATA-82: Apex's own image folder stays out of the name index by design (indexed, a lookup falls back to a conversion made for a different setting). (not a gap)
- AP-RND-02: render device kept until exit; no idle disposal (lives in the kit's viewport crate; dropping it drops every GPU cache). (low)
