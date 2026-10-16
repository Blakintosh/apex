# Viewport spike

**Question:** can Apex's D3D11 preview live inside a GPUI window, with GPUI's menus, popovers, tooltips and dialogs drawn over it, at full frame rate and without copying frames?

**Answer: yes.** No GPUI fork is needed, and nothing is copied.

## How it works

GPUI on Windows draws with D3D11 into a composition swap chain, and attaches it to the window as a *topmost* DirectComposition target. When the window's background is `Transparent`, GPUI clears to transparent.

The viewport (`src/gfx.rs`) has three parts:

- **A non-topmost target.** It makes its own D3D11 device and DirectComposition device, and gives each window a target that is not topmost. That target composes *under* GPUI's.
- **One visual per viewport.** Each visual holds its own composition swap chain (B8G8R8A8, flip-sequential, frame-latency waitable). It is placed in physical pixels of the client area, the same space as GPUI's swap chain.
- **A hole in the UI.** The UI paints a surface for every region except the viewport, which leaves a hole there. The 3D shows through the hole, and everything GPUI draws over the hole composites on top.

A render thread draws when asked: a camera change, a move or a resize. It can also draw every vsync for animated content. Present and the composition commit happen together, so a viewport that moves shows its new frame in its new place in one composition.

## What was measured

Machine: RTX 4070, 2560×1440 at 360 Hz as the main display, 4K at 150% as the second. 100×100 instanced cubes. Driven with Chase (`chase.toml`, `chase set stats|view|camera`), captured from the screen.

| Check | Result |
|---|---|
| Menu-bar menu, kit popover (Lighting), tooltip, kit dialog with scrim, over the 3D | ✅ All composite over it. The scrim dims the 3D. |
| On-demand frames | ✅ 60 camera steps gave exactly 60 frames. Idle draws nothing. |
| Continuous frames | ✅ Locked to the compositor (360 fps at 360 Hz) |
| Request → Present | ~0.1–5 ms. At most one composition frame more to the screen. |
| CPU per frame (record + submit) | 0.01 ms at 100×100 cubes. 2.7 ms at 700×700 (490k instances). |
| Two viewports in a split, dragging the split | ✅ Both follow the seam exactly |
| Pop-out OS window with its own viewport | ✅ (one target per window) |
| Programmatic resize sweep, 24 sizes ±120 px, captured mid-sweep | ✅ The 3D's edges sat on the panels' edges in every frame. The desktop never showed through. |
| Moved to the 150% display (2993×2066 physical) | ✅ The 3D and the hole line up |
| Adapter | Same as GPUI's (adapter 0) |

## What the real thing needs (titanium-kit `viewport` crate, then Apex)

1. **Keep the hole a hole.** Nothing may paint behind a viewport: the window background is `Transparent`, the kit root's background token is transparent, and every pane paints its own surface. Titanium should give a `Viewport` element and a root that paints around it, so apps can't get this wrong.
2. **Hide a viewport that isn't painted.** When it scrolls away or its tab changes, GPUI's opaque UI covers it already, but a continuous viewport would still draw. Track visibility per GPUI frame and park the visual.
3. **A backstop.** Put a solid visual at the root of our target, in the theme's base colour. Then if a resize ever outruns the 3D for a frame, the gap shows the base colour, not the desktop. The scripted sweep never showed a gap, but a hand-dragged resize in the modal sizing loop hasn't been tried.
4. **Clipping.** A viewport in a clipped container needs `SetClip` from GPUI's content mask. Apex's previews fill their panes, so this can come later.
5. **Device loss.** Recreate the device, swap chains and targets, as Apex's `RecreateAfterLoss` does.
6. **Tests.** `chase shot` (GPUI's `render_to_image`) sees the hole, not the 3D. `chase capture` (titanium-kit 24203f7) captures the window as the screen shows it, 3D included, in about 25 ms, even while covered: use it for screens with a preview. Golden frames of the renderer itself should still come from its own offscreen readback (Apex.Shots already does this), so they don't depend on the window.
7. **Input.** Overlays on the viewport must `occlude()`, so a click on a chip doesn't also start an orbit. Drags use window-level mouse listeners, so they keep working outside the viewport.
8. **Threading.** Apex renders on the UI thread today. Here a render thread owns the device, and the UI only sends requests, so a heavy frame can't stall the UI. The port should keep that: the renderer's state lives on the render thread, and the UI sends commands.

## Not tried yet

- A hand-dragged window resize (the modal sizing loop).
- Mica.
- Maximise.
- The moment a window crosses between displays of different DPI.
- A real Apex frame (G-buffer, SSAO, OIT): the cubes prove the plumbing, not the renderer's cost.

The fallback, rendering offscreen and copying into a GPUI image, wasn't needed. It still suits thumbnails.

## Run

```
cargo build -p viewport-spike -p chase
target/debug/chase launch app
target/debug/chase set view animate        # or still, cubes:300, second, popout
target/debug/chase set stats main
```

Until titanium-kit is pushed, cargo needs the `insteadOf` environment variables from Blackbird's notes.
