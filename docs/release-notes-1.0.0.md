# Apex 1.0.0

Apex is out of preview. 1.0.0 is a rewrite in Rust on GPUI: the same GDTs, deffiles and shortcuts as 0.4.4, in a
faster app with no .NET runtime to carry. Settings, backups, the unsaved session and extensions stay in the same
folders as before.

- **Live preview.** The preview is a D3D11 renderer drawing APE's own preview frame with APE's shaders from your
  install, so models, materials and xanims look as they do in APE. It redraws as you edit, before you save.
- **Animations and sound.** An xanim opens with its notetracks in a dock under the preview, beside its properties: a
  timeline with a scroll bar and zoom, and a note list you edit in place. Sound notes play their aliases as the
  playhead passes them, through one shared output.
- **Themes.** The new Titanium look, sharp and edge to edge, follows Windows' light or dark setting, or pick one of
  Graphite, Slate, High contrast, Light, and two new ones: **Treyarch** and **Treyarch Light**, in the Mod Tools'
  orange. Search the palette for "theme".
- **Managed extensions.** An extension installed by its own setup (a `bo3mt.components/1` component, such as Weapon
  Tech) is found through the installer's records, with nothing to copy into `%AppData%\Apex\extensions`. Folders you
  put there still load. **Settings → Extensions** lists every extension Apex found, each with a switch, and picks the
  recoil preview when more than one extension offers it.
- **Preview modules.** An extension's preview module (kick, sway, springs) is a separate DLL it names as its
  `simulator`, not part of Apex. Apex still asks before loading one, and remembers that exact file.
- **Faster startup.** The window is up and usable while the install loads behind it.
- **Safer saves.** A GDT is written to a staged copy and swapped in whole, so a failed save leaves the old file as it
  was. The last 10 versions of each GDT are still kept in `%LocalAppData%\Apex\backups`.
