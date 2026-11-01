# Hot patching Apex

GPUI 0.3.10 ships Subsecond hot patching. Under `dx serve --hot-patch`, Apex builds once, then each saved change to
the `apex` crate is compiled and patched into the running app, which redraws with its state kept (open tabs, the
preview, scroll positions). Measured: a label in `commands.rs` was on screen 4.6 s after saving.

```sh
sh ../titanium-kit/tools/install-dx.sh   # once: dioxus-cli 0.7.10 with the Windows stub fix (titanium-kit docs/chase.md)
cd rust
dx serve --hot-patch -p apex --features hot-reload --platform windows "--rustc-args=-Clink-arg=/STACK:33554432"
```

Add `--features "hot-reload chase"` to drive it with Chase as well.

- **Stock dx 0.7.10 crashes Apex on the first patch.** Its Windows stubs clobber RAX, which carries `__chkstk`'s frame
  size, so any patched function with a frame over 4 KB probes off the stack. `install-dx.sh` builds dx with the fix.
- **Thread-locals stay out of the `apex` crate.** dx recompiles the whole crate into each patch, and on Windows a
  patch's own code reaches thread-locals through the wrong TLS slot (an access violation on the next frame). The crash
  bookkeeping's thread-locals live in `ap_files::crash::thread_state` for this reason; add new ones to a library crate.
- **What needs a rebuild** (`r` in dx): a change to a struct's fields, to `main`, or to a library crate (`ap-*`,
  Titanium; Titanium's gallery patches its own crate through `titanium-kit/tools/hot.sh`).
- **The stack:** 32 MB for the main thread; a debug GPUI frame is deep.
- **Debug builds only:** GPUI's build script turns hot reload off in release, so the feature can't ship. In a
  hot-reload build Apex has no exe icon: dx embeds window resources of its own and two icons don't link.
