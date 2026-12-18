<p align="center">
  <img src="docs/assets/icon.png" alt="" width="96" height="96">
</p>

<h1 align="center">Apex</h1>

Apex replaces Treyarch's Asset Property Editor (APE) for Black Ops III. It edits the same GDTs using your install's deffiles and renders previews with APE's own shaders, in a faster single-window app with real undo, keyboard shortcuts, and unsaved work kept on disk if anything crashes.

You can install it in place of APE (your original APE is backed up and put back if you uninstall) or alongside it as `Apex.exe`, which [Blackbird](https://github.com/Blakintosh/blackbird) opens automatically.

<p align="center">
  <img src="docs/screenshots/editor-dark.png" alt="Apex editing an xmodel with a live 3D studio preview" width="860">
</p>

<p align="center">
  <img src="docs/screenshots/animation.png" alt="Xanim preview with viewhands and the notetracks timeline" width="425">
  <img src="docs/screenshots/material.png" alt="Live PBR material preview with texture map thumbnails" width="425">
</p>

<p align="center">
  <img src="docs/screenshots/editor-light.png" alt="The same xmodel in the light theme" width="425">
  <img src="docs/screenshots/command-palette.png" alt="Quick Open and command palette, opened with Ctrl+P" width="425">
</p>

<p align="center"><sub>Live 3D xmodel, animation notetracks, PBR material previews, light theme, and Quick Open in Apex 1.0.0.</sub></p>

## What it does

- **Quick Open (`Ctrl+P`):** Jump to any asset by name, or filter with queries like `type:weapon prop:damage>=100`. Type `>` for commands or `@` to jump to a property on the open asset.
- **Live 3D previews:** Models, materials, and xanims render live in D3D11 using APE's own shaders from your install, redrawing as you edit before you save. Keep the preview docked, maximise it (`Ctrl+Shift+M`), hide it (`Ctrl+Alt+P`), or pop it out into its own window (`Ctrl+Shift+O`).
- **Animations and sound:** Xanims open with a notetracks dock underneath, with a zoomable timeline and inline note editing. Sound notes play their aliases through one shared audio output as the playhead passes them.
- **Inheritance and change views:** Switch any form between All, **Set** (only properties with values, plus **Add property**), Changed, Problems, and Overrides to see what an asset inherits and what you changed.
- **Grid view for matrix sections:** Two-dimensional sections (like impact effects by surface and hit type) open as a grid, with a toggle back to the plain list whenever you want.
- **Side-by-side Compare (`Ctrl+D`):** Line up two or more assets of the same type to compare properties and copy values across.
- **References and navigation:** View an asset's **Uses**, **Used by**, and **Family** (parent and derived assets) from the header's More actions menu, or hit **F12** on a reference field to open it.
- **Safe saving and crash recovery:** Nothing writes to disk until you hit save (`Ctrl+S`). Apex stages writes and swaps files atomically, keeps the last 10 backups of every file, asks before overwriting a GDT that changed on disk, and keeps unsaved edits across crashes or restarts.
- **Themes and display:** Follows Windows light/dark mode (and Windows High Contrast), or pick from Graphite, Slate, High contrast, Treyarch, Treyarch Light, and Light. Adjust UI **Text size** (`Ctrl+=`, `Ctrl+-`, `Ctrl+0`) and toggle OLED-friendly grayscale text smoothing in **Tools → Settings…**.
- **Extensions:** Supports external extensions that add custom fields, tables, sections, and optional preview simulators. See [Extensions](#extensions).

## Requirements

- Windows 10 or 11 (64-bit)
- Call of Duty: Black Ops III with the Mod Tools installed

Apex is a single `Apex.exe` with nothing else to install: no .NET runtime and no Visual C++ redistributable.

## Installing and updating

Grab `apex-setup.exe` from the [Releases](https://github.com/Blakintosh/apex/releases) page and run it. Pick **Replace** to install in place of APE (your original APE is backed up), or **Alongside** to install `bin\Apex.exe` next to it, which Blackbird picks up automatically. For a manual install, unzip `apex-<version>-win-x64.zip` into your `Call of Duty Black Ops III` folder.

Apex finds your BO3 install through Steam. If it's somewhere else, click **Locate…** and point it at your `Call of Duty Black Ops III` folder (the one with `deffiles` and `source_data`), and it will remember that folder next time.

Apex checks for updates in the background and offers to install them right away or when you close the window. To check manually, use **Help → Updates**, **Tools → Check for updates**, or click the version number in the title bar.

## Uninstalling

Run `apex-setup.exe` and pick **Uninstall**. If Apex replaced APE, the installer puts APE back and cleans up what it installed.

Apex keeps its own data in `%AppData%\Apex` (settings and manual extensions) and `%LocalAppData%\Apex` (backups, session journal, caches, and logs). Delete those two folders if you want everything removed.

## Keyboard shortcuts

| Shortcut | Action |
| --- | --- |
| `Ctrl+P` | Go to asset (`>` for commands, `@` for a property) |
| `Ctrl+Shift+P` | Show all commands |
| `Ctrl+E` | Recent assets |
| `Ctrl+N` / `Ctrl+Shift+N` | New asset / new GDT |
| `Ctrl+S` | Save all |
| `Ctrl+Z` / `Ctrl+Y` (`Ctrl+Shift+Z`) | Undo / redo |
| `Ctrl+F` | Filter properties on the open asset |
| `Ctrl+Shift+F` | Search assets in the Explorer |
| `Ctrl+D` | Compare assets |
| `F12` | Go to referenced asset |
| `F2` | Rename |
| `Alt+Left` / `Alt+Right` | Back / forward (mouse side buttons work too) |
| `Ctrl+T` / `Ctrl+W` / `Ctrl+Tab` | New tab / close tab / next tab |
| `Ctrl+Shift+B` | Show or hide xanim properties |
| `Ctrl+Shift+M` | Maximise or restore the preview layout |
| `Ctrl+Alt+P` | Show or hide the 3D preview |
| `Ctrl+Shift+O` | Pop out or dock the preview window |
| `Ctrl+=` / `Ctrl+-` / `Ctrl+0` | Bigger text / smaller text / default text size |
| `F6` / `Shift+F6` | Move focus to the next / previous pane |

## Extensions

Extensions add fields, record tables, and sections to asset types Apex already edits (like custom weapon recoil settings). Apex doesn't ship any extensions of its own.

Extensions installed via a `bo3mt.components/1` setup (such as Weapon Tech) are detected automatically, or you can drop an extension folder into `%AppData%\Apex\extensions`. You can toggle discovered extensions under **Tools → Settings…**.

Because APE drops keys its deffiles don't declare, Apex keeps extension data in a `<name>.gdtx` sidecar beside each GDT. An extension can also bring a native preview `simulator` DLL to drive weapon preview motion (kick, springs, and spray overlay). Native DLLs run with your Windows permissions, so Apex prompts inside the preview before loading one and remembers your choice for that exact file hash. Only load modules you trust.

If you want to write an extension, see [docs/extensions.md](docs/extensions.md).

## Saving and recovery

Nothing touches your GDTs until you save (`Ctrl+S`). When you do:

- Each file is written to a temporary copy and swapped in whole, so a failed save leaves the original GDT intact.
- Before overwriting a GDT or `.gdtx`, Apex copies the old version into `%LocalAppData%\Apex\backups` (keeping the last 10 per file). Run **Restore previous version of this GDT** from the command palette to roll back.
- If a file changed on disk since Apex loaded it, saving asks what you want to do instead of overwriting it.
- Unsaved edits are written to `%LocalAppData%\Apex\session` until you save or discard them, so your changes survive a crash or restart.

## Crashes and bug reports

If something goes wrong, Apex writes a log to `%LocalAppData%\Apex\logs` and keeps your unsaved changes.

Report bugs on [GitHub Issues](https://github.com/Blakintosh/apex/issues). Say what you were doing, what you expected, and what actually happened, and attach the newest log from `%LocalAppData%\Apex\logs` (the asset name and GDT help too).

## Known gaps

A few things from APE aren't in Apex yet:

- Image composites aren't supported.
- Deffile warning labels (such as `INVALID MATERIAL TYPE`) aren't shown.
- No Undelete for deleted assets.
- No per-field "Reset to deffile default" (whole-asset reset works).
- No manual LOD switcher in the 3D preview.
- File fields don't have Open, Show in Explorer, or Copy path actions yet.
- Bulk table-mode editing from search results isn't implemented yet.
- Rows added by a deffile button outside the schema only show up after reopening the asset.

## Building from source

Install Rust via `rustup`. [rust/rust-toolchain.toml](rust/rust-toolchain.toml) pins the exact version and rustup fetches it automatically.

```powershell
cd rust
cargo build --release --locked
cargo test --workspace --locked
cargo xtask release --allow-dirty
```

`cargo xtask release` builds `Apex.exe` with a static C runtime, checks that no paths from your machine leaked into the binary, and packs `artifacts\apex-<version>-win-x64.zip` with `apex.json` (generated from `components.json` with the version, sizes, and SHA-256 hashes). If `gscode-installer` is checked out beside this repo, it builds `apex-setup.exe` as well. Without `--publish`, it's a dry run: nothing is tagged or uploaded.

See [docs/rust/testing.md](docs/rust/testing.md) for the test tiers and pre-release checklist.

## Licence

Apex is free software under the [GNU General Public License, version 3](LICENSE): you may use, modify, and share it, as long as anything you distribute stays under the same licence with source available.

Apex uses third-party Rust crates listed in [rust/Cargo.toml](rust/Cargo.toml) and [rust/Cargo.lock](rust/Cargo.lock) (including GPUI, GPUI Kit, and Titanium Kit) along with the Public Sans and Source Code Pro fonts (SIL Open Font License). No Treyarch shaders, bytecode, or textures are included in this repo; Apex reads them from your local Black Ops III install at runtime.

Apex is not made by or affiliated with Treyarch or Activision. Call of Duty and Black Ops are their trademarks.
