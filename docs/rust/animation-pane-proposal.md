# Animation editing in Rust Apex

Design proposal for editable xanim tabs. The [parity decisions](parity.md#decisions) describe the December 2026 implementation. The measurements below describe the previous editor and the design targets.

**Keep Preview in its usual left slot. Give the right editor a full-clip ruler above a chronological list. Give only the selected action a second, frame-sized scale.** The overview answers “where does this happen?” and the local scale answers “is it two frames early?”

## Why this fits Apex

The 1100 px design capture of `vm_an94_t7_reload` opens on an apparently empty timeline. The 700 px work area loses 440 px to the list, then 98 px to lane labels and padding. At 14 px per frame, about 12 frame intervals fit. The first event is at 23. Even the 1600 px capture cuts through the events at 44. The minimum zoom still needs 651 px for 79 intervals and the lane furniture.

The fixture has six editable actions and six exported cues. Three actions coincide at 23, two at 44 and one at 47. Four actions play sounds, yet Sound is empty because all six use general GDT slots. The interface currently exposes the storage categories more prominently than what the actions do.

## Layout contract

| Region | Proposed behavior |
| --- | --- |
| Left column | Keep Preview, Assets and Filters at their saved sizes across asset types. Keep lock, hide, enlarge and pop-out. Put the current frame and the event at that pose in a small overlay. No extra transport rows for the actively edited clip. |
| Editor header | Keep the normal asset header. Offer Notetracks and Properties. Open on Notetracks when there are actions or cues, otherwise Properties with a visible Add note command. Remember the user's choice for that tab. |
| Timing area | Pin playback, frame entry, loop, Play around and Add note above a fit-to-clip ruler. Reserve a single line of frame cells for precise edits. With no selection the cells step the pose. With an editable selection the label changes to “Move [name]”. |
| List | Use the rest of the height. Keep Frame, Action and Parameter readable. Show only applicable extra fields, such as Bone. Use an inline editor for the active row. Keep the existing property widgets, validation, jump-to-field and undo. |

Size from the editor's measured width. At 420 px, put secondary commands in overflow and show seven local cells. At roughly 680 px, show thirteen cells and full parameter names where possible. When 760 px of working room plus the saved properties width fit, show Properties alongside. On very wide screens let properties take spare space and cap the timing area at about 1040 px. Keep cells at a comfortable fixed pitch, adding frames up to 25 before letting the rest of the row hold shortcuts and timing details. These are starting measurements to test at enlarged text sizes. Never resize the left column to make room for Properties.

Use the existing Titanium pane headers, hairlines, tabular numeric styles and selection accent. Only the list scrolls vertically. Loading, selecting a row and resolving an alias must leave the ruler, list origin and preview rectangle fixed.

## Editing a stack of events

1. Click the count at 23. Pause at that pose, reveal the three editable actions and select the first. The list remains in context. Click again or use Up and Down to walk the rows. A row click seeks too. Tabbing into a text field leaves playback alone.
2. Pick `fly_an94_mag_out`. The local scale shows frames 17–29. Drag to 25. Show a thin origin mark at 23, a live marker at 25, the delta +2 and the new pose in Preview. Keep the scale and rows stationary under the pointer. Release writes one change, sorts by frame and retains focus by slot ID. Escape restores the pose and writes nothing.
3. Choose **Play around**. Play from about 0.4 seconds before the event to 0.4 seconds after, clipped to the animation. Return paused to the edited frame. Offer Repeat range and Solo selected. Reuse the same sound take for comparisons and offer a fresh take separately.
4. For a distant move, scrub the overview then choose **Move to playhead**, drag the selected marker directly, or type the frame. Scrubbing alone never changes an action.

Keep Space for play, arrows for stepping, Shift+arrows for nudging, Ctrl+arrows for adjacent events, Enter for editing, and Insert for adding at the playhead. Scope commands outside text entry. Expose the shortcuts beside their menu commands. Add a searchable action picker with recent choices, then focus the relevant parameter. Offer Duplicate at playhead for repeated events. Show why Add is unavailable when a category is full.

### Dense clips, sources and errors

- Draw exact ticks at every occupied frame. A count means actions at that exact frame. When adjacent frames share a pixel, open a list of their frame numbers and names. Never imply simultaneity. On long clips a draggable range on the overview can expand the local scale without losing the whole-clip position.
- Show **Actions 6** and **From anim 6** separately. Keep export ticks hollow and reference rows collapsed by default when editable actions exist. Show them automatically for export-only clips. Filter by action family, alias, tag or problem across all slot prefixes. Keep storage category available in details.
- Offer **Add linked action** on a reference cue. A linked action names its source and offers **Detach at current frame**, preserving the effective frame in the same undo step. A missing or ambiguous name deserves a visible warning. Matching text alone never establishes a link.
- Reserve Start and End for boundary actions. At frame 0, explicitly offer Start or the first legal ordinary frame, 1. For 80 frames show **F23 / 79** and put “80 frames” in details. Flag out-of-range frames with the actual value. Keep editable GDT rows usable if the clip fails to load.
- Preserve a pinned preview of another asset. Show “Preview locked to [asset]” and **Show this animation**. Suppress hidden playback. A pop-out following the active animation uses the same playhead and selection.

## Preview setup

Put **Auto · First person** or **Auto · Orbit** and **Viewhands** in the preview controls. Keep setup reachable when the model fails, the camera tag is missing or the asset already has a preview model. The flyout shows the effective hands, weapon asset, view model, where each came from and any mismatch. Provide a searchable compatible model picker, **Use for this preview**, **Set as default**, **Reset to Auto** and a link to Settings → Preview. Preview choices never dirty the GDT.

- **Camera.** In Auto require a usable camera tag and strong evidence of a viewmodel clip, such as a direct viewmodel animation reference or a compatible first-person rig with a matching clip convention. A name alone is weak evidence. Orbit is the fallback. Remember explicit camera overrides per tab. Keep FOV shared.
- **Hands.** An explicit temporary override wins for this preview. Auto respects the asset's usable `previewModel`, then the existing preference between the user's default and the weapon's `handModel`, then compatible sibling hands and the last compatible session choice. Explain skipped choices. When nothing fits, show **Choose viewhands** in place.
- **Weapon association.** Respect an explicit choice, including None. Prefer a verified reference from the asset that opened this clip, then unique direct references from effective document values, then compatible siblings on the same normalized skeleton path. Preserve authored `previewAttachModel` and tag overrides when composing the scene. Compare rig fit before guessing. Group equivalent visual results. If materially different candidates tie, show **Choose weapon** with reasons. Camera selection can succeed independently.
- **Freshness.** Index all candidates and their referring fields. Overlay inherited and unsaved values on disk data, including removed references. Invalidate affected entries on edits, undo, rename and file reload. Keep the frame through a composition change.

## Sound preview

The current audio path resolves local WAV variants, chooses uniformly and varies linear gain between the two CSV volume values. Keep that fallback. Check real project CSV headers, defaults and units before adding pitch range, selection weights, probability, start delay and loop behavior. Keep selection weights distinct from the chance that a trigger plays. Interpret explicit start and stop actions together. Cancel pending starts and active loops on pause, seek, clip replacement and close.

Use one resolved playback description for an action's audition button, Play around and normal playback. Offer a dry sample for diagnosis. Show which variant played and which settings were applied. Distinguish pending, unknown alias, missing raw file and decode failure. Mark unsupported mix behavior as approximate. Keep scrubbing quiet during retiming and avoid rebuilding or silencing unrelated sounds for a frame-only change.

## Implementation and acceptance

1. Remove the special in-editor preview placement and fold rule. Reuse the existing animation pane, playback clock and dock commands. Change the Rust parity expectations and Chase scenarios that require the old layout or forbid row seeking.
2. Implement the ruler, selection, frame cells and list around the existing note IDs. Separate transient drag state from committed edits. Reorder after commit. Add Play around before expanding the editing feature set.
3. Expose preview setup and provenance, then update camera and candidate resolution. Extend audio with representative CSV fixtures and deterministic trigger tests.

Run the reload task at 1100 × 640, 1600 × 1000, an ultrawide width and enlarged text. Open a model, switch to the clip and back. The preview and first asset row must keep their bounds. Without zooming or horizontal scrolling, move one action from 23 to 25, replay it and undo. The other actions and all exported cues must stay put. Repeat with a long clip, adjacent frames, ambiguous references, a pinned preview, a missing alias and no renderable model.
