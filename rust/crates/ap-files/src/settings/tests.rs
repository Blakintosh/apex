//! Tests for the settings, named after the AP-SET rows of docs/rust/parity.md. Everything runs in temp folders;
//! nothing here touches `%APPDATA%\Apex` or `%LOCALAPPDATA%\Apex`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "tests")]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc;
use std::time::{Duration, Instant, UNIX_EPOCH};

use super::*;

/// A waiter that never waits, so the locked-file retry costs nothing.
struct NoWait;

impl Waiter for NoWait {
    fn now(&self) -> Instant {
        Instant::now()
    }

    fn wait(&self, _duration: Duration) {}
}

/// Lets `duration` pass without `thread::sleep`: waits on a channel nobody sends to.
fn pause(duration: Duration) {
    let (_keep_open, nothing) = std::sync::mpsc::channel::<()>();
    let _ = nothing.recv_timeout(duration);
}

fn dir() -> tempfile::TempDir {
    tempfile::tempdir().expect("a temp folder")
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).expect("the file")
}

/// What 0.4.4 writes for a fresh install (System.Text.Json, indented, CRLF, no final newline).
const DEFAULTS_044: &str = "{\r\n  \"ExplorerWidth\": 248,\r\n  \"RightColumnWidth\": 352,\r\n  \"PreviewPaneHeight\": null,\r\n  \
\"ExplorerVisible\": true,\r\n  \"InspectorVisible\": true,\r\n  \"Grouping\": \"Gdt\",\r\n  \"Theme\": \"System\",\r\n  \
\"PreviewLightState\": \"Morning\",\r\n  \"PreviewFloating\": false,\r\n  \"PreviewWindow\": null,\r\n  \"Pinned\": [],\r\n  \
\"PinnedGdts\": [],\r\n  \"Bo3Root\": null,\r\n  \"StocklibPath\": null,\r\n  \"CloneTarget\": null,\r\n  \
\"SoundAliasFile\": null,\r\n  \"Recent\": [],\r\n  \"DockHeights\": {},\r\n  \"DocksCollapsed\": [],\r\n  \
\"LastUpdateCheckUtc\": null,\r\n  \"LastSeenVersion\": null,\r\n  \"SyncWithRadiant\": true\r\n}";

/// A used 0.4.4 file: every key set.
const USED_044: &str = "{\r\n  \"ExplorerWidth\": 301.5,\r\n  \"RightColumnWidth\": 400,\r\n  \"PreviewPaneHeight\": 260,\r\n  \
\"ExplorerVisible\": false,\r\n  \"InspectorVisible\": true,\r\n  \"Grouping\": \"Type\",\r\n  \"Theme\": \"Dark\",\r\n  \
\"PreviewLightState\": \"Night\",\r\n  \"PreviewFloating\": true,\r\n  \"PreviewWindow\": {\r\n    \"X\": -1200,\r\n    \
\"Y\": 80,\r\n    \"Width\": 900.25,\r\n    \"Height\": 600,\r\n    \"Maximized\": false\r\n  },\r\n  \"Pinned\": [\r\n    \
\"ar_standard\",\r\n    \"zm_caf\\u00E9\"\r\n  ],\r\n  \"PinnedGdts\": [\r\n    \"zm\\\\weapons.gdt\"\r\n  ],\r\n  \
\"Bo3Root\": \"I:\\\\SteamLibrary\\\\steamapps\\\\common\\\\Call of Duty Black Ops III\",\r\n  \"StocklibPath\": null,\r\n  \
\"CloneTarget\": \"usermap:zm_guns\",\r\n  \"SoundAliasFile\": \"C:\\\\x\\\\a.csv\",\r\n  \"Recent\": [\r\n    {\r\n      \
\"Name\": \"ar_standard\",\r\n      \"OpenedUtc\": \"2026-10-10T19:15:35.5663906Z\"\r\n    },\r\n    {\r\n      \
\"Name\": \"zm_cafe\",\r\n      \"OpenedUtc\": \"2026-10-09T08:00:00Z\"\r\n    }\r\n  ],\r\n  \"DockHeights\": {\r\n    \
\"xanim\": 180,\r\n    \"Sound\": 96.5\r\n  },\r\n  \"DocksCollapsed\": [\r\n    \"xanim\"\r\n  ],\r\n  \
\"LastUpdateCheckUtc\": \"2026-10-10T19:15:35.5663906Z\",\r\n  \"LastSeenVersion\": \"0.4.4\",\r\n  \
\"SyncWithRadiant\": false\r\n}";

fn with_version(golden: &str) -> String {
    let at = golden.rfind("\r\n}").expect("an object");
    format!("{},\r\n  \"SchemaVersion\": 1{}", &golden[..at], &golden[at..])
}

// ── AP-SET-01, AP-SET-12: the schema, and 0.4.4's file read as it is ─────────────────────────────────────────────

#[test]
fn ap_set_01_defaults_are_0_4_4s() {
    let s = UiSettings::default();
    assert_eq!((s.explorer_width, s.right_column_width, s.preview_pane_height), (420.0, 352.0, None));
    assert!(s.explorer_visible && s.inspector_visible && s.sync_with_radiant);
    assert_eq!((s.grouping.as_str(), s.theme.as_str(), s.preview_light_state.as_str()), ("Gdt", "System", "Morning"));
    assert!(!s.preview_floating && s.preview_window.is_none());
    assert!(s.pinned.is_empty() && s.pinned_gdts.is_empty() && s.recent.is_empty() && s.docks_collapsed.is_empty());
    assert!(s.dock_heights.is_empty());
    assert!(
        s.bo3_root.is_none() && s.stocklib_path.is_none() && s.clone_target.is_none() && s.sound_alias_file.is_none()
    );
    assert!(s.last_update_check_utc.is_none() && s.last_seen_version.is_none());
}

#[test]
fn ap_set_01_a_fresh_file_is_0_4_4s_text_plus_the_schema_version() {
    // Apex's left column starts wider than 0.4.4's Explorer (EXPLORER_DEFAULT_WIDTH); the rest is 0.4.4's text.
    let golden = DEFAULTS_044.replacen("\"ExplorerWidth\": 248,", "\"ExplorerWidth\": 420,", 1);
    assert_eq!(to_json(&UiSettings::default()), with_version(&golden));
}

#[test]
fn grayscale_text_is_on_by_default_and_written_only_when_off() {
    let mut s = UiSettings::default();
    assert!(s.grayscale_text);
    assert!(!to_json(&s).contains("GrayscaleText"), "a default file stays 0.4.4's");
    s.grayscale_text = false;
    let json = to_json(&s);
    assert!(json.contains("\"GrayscaleText\": false"), "{json}");
    assert!(!parse(&json).unwrap().grayscale_text);
}

#[test]
fn the_previews_rendering_options_default_to_off_and_animated_and_are_written_only_when_changed() {
    let d = UiSettings::default();
    assert_eq!((d.preview_skybox_blur, d.preview_loader_animated), (0.0, true), "default: a sharp sky, the animated loader");
    let fresh = to_json(&d);
    assert!(!fresh.contains("PreviewSkyboxBlur") && !fresh.contains("PreviewLoaderAnimated"), "a default file stays 0.4.4's");
    let s = UiSettings { preview_skybox_blur: 0.37, preview_loader_animated: false, ..UiSettings::default() };
    let json = to_json(&s);
    assert!(json.contains("\"PreviewSkyboxBlur\": 0.37,"), "whole percents, as short as a double is written: {json}");
    assert!(json.contains("\"PreviewLoaderAnimated\": false"), "{json}");
    let back = parse(&json).unwrap();
    assert_eq!((back.preview_skybox_blur, back.preview_loader_animated), (0.37, false));
    // The whole sky is `1`, not `1.0`.
    assert!(to_json(&UiSettings { preview_skybox_blur: 1.0, ..UiSettings::default() }).contains("\"PreviewSkyboxBlur\": 1,"));
    // A number that isn't one is "off", and isn't written.
    assert!(!to_json(&UiSettings { preview_skybox_blur: f32::NAN, ..UiSettings::default() }).contains("PreviewSkyboxBlur"));
}

#[test]
fn the_preview_background_defaults_to_the_skybox_and_is_written_only_when_changed() {
    let d = UiSettings::default();
    assert_eq!((d.preview_background.as_deref(), d.preview_background_shade, d.preview_studio_grid), (None, None, false), "default: the sky, no grid");
    let fresh = to_json(&d);
    assert!(!fresh.contains("PreviewBackground") && !fresh.contains("PreviewStudioGrid"), "a default file stays 0.4.4's");
    let s = UiSettings { preview_background: Some("Solid".into()), preview_background_shade: Some(0.333), preview_studio_grid: true, ..UiSettings::default() };
    let json = to_json(&s);
    assert!(json.contains("\"PreviewBackground\": \"Solid\""), "{json}");
    assert!(json.contains("\"PreviewBackgroundShade\": 0.33,"), "whole percents: {json}");
    assert!(json.contains("\"PreviewStudioGrid\": true"), "{json}");
    let back = parse(&json).unwrap();
    assert_eq!((back.preview_background.as_deref(), back.preview_background_shade, back.preview_studio_grid), (Some("Solid"), Some(0.33), true));
    // A shade that isn't a number isn't written; one from a file is taken as it is (the app clamps it).
    assert!(!to_json(&UiSettings { preview_background_shade: Some(f32::NAN), ..UiSettings::default() }).contains("PreviewBackgroundShade"));
    assert_eq!(parse(r#"{"PreviewBackground": "Mirror", "PreviewBackgroundShade": 7}"#).unwrap().preview_background_shade, Some(7.0));
    // A file from before the option reads as the sky.
    for old in [DEFAULTS_044, USED_044, r#"{"PreviewSkyboxBlur": 0.5, "SchemaVersion": 1}"#] {
        let s = parse(old).unwrap();
        assert_eq!((s.preview_background.as_deref(), s.preview_background_shade, s.preview_studio_grid), (None, None, false), "{old}");
    }
}

#[test]
fn a_file_from_before_the_rendering_options_reads_with_their_defaults() {
    // 0.4.4's own files, and a file of this port from before the options: neither names them.
    for old in [DEFAULTS_044, USED_044, r#"{"PreviewSdrOutput": true, "PreviewHdrWhite": 250, "PreviewShape": "Cube", "SchemaVersion": 1}"#] {
        let s = parse(old).unwrap();
        assert_eq!((s.preview_skybox_blur, s.preview_loader_animated), (0.0, true), "{old}");
    }
    // What such a file did say is kept beside them.
    let s = parse(r#"{"PreviewSdrOutput": true, "PreviewHdrWhite": 250, "PreviewSkyboxBlur": 0.5}"#).unwrap();
    assert_eq!((s.preview_sdr_output, s.preview_hdr_white, s.preview_skybox_blur), (true, Some(250), 0.5));
    // A whole number is a fraction too, and an older version reading a newer file keeps the key it doesn't know.
    assert_eq!(parse(r#"{"PreviewSkyboxBlur": 1}"#).unwrap().preview_skybox_blur, 1.0);
    assert!(matches!(parse(r#"{"PreviewSkyboxBlur": "soft"}"#), Err(ParseError::Invalid(_))));
}

#[test]
fn the_explorer_filters_are_written_only_once_set_and_come_back_as_left() {
    assert!(UiSettings::default().explorer_filters.is_none(), "default: empty boxes, every row off");
    assert!(!to_json(&UiSettings::default()).contains("ExplorerFilters"), "a default file stays 0.4.4's");
    let mut s = UiSettings::default();
    let filters = ExplorerFilters { name: "ak47".into(), types: "xanim, xmodel".into(), gdts: String::new(), values: "looping=1".into(), on: [true, false, false, true] };
    s.explorer_filters = Some(filters.clone());
    assert_eq!(parse(&to_json(&s)).unwrap().explorer_filters, Some(filters));
}

#[test]
fn the_default_viewhands_are_written_only_once_set_and_the_preference_only_when_off() {
    let mut s = UiSettings::default();
    assert!(s.default_viewhands.is_none() && s.prefer_default_viewhands, "default: none, and mine wins");
    s.default_viewhands = Some("c_hands".into());
    s.prefer_default_viewhands = false;
    let json = to_json(&s);
    assert!(json.contains("\"DefaultViewhands\": \"c_hands\"") && json.contains("\"PreferDefaultViewhands\": false"), "{json}");
    let back = parse(&json).unwrap();
    assert_eq!((back.default_viewhands.as_deref(), back.prefer_default_viewhands), (Some("c_hands"), false));
    assert!(!to_json(&UiSettings::default()).contains("Viewhands"), "a default file stays 0.4.4's");
}

#[test]
fn ap_set_12_a_fresh_0_4_4_file_reads_as_the_defaults() {
    let read = parse(DEFAULTS_044).unwrap();
    assert_eq!(read, UiSettings { explorer_width: 248.0, ..UiSettings::default() }, "its 248 is kept, as a saved width");
    assert_eq!(read.schema_version, 0, "0.4.4 wrote no version");
}

#[test]
fn ap_set_12_a_used_0_4_4_file_reads_every_key() {
    let s = parse(USED_044).unwrap();
    assert_eq!((s.explorer_width, s.right_column_width, s.preview_pane_height), (301.5, 400.0, Some(260.0)));
    assert!(!s.explorer_visible && s.inspector_visible && !s.sync_with_radiant);
    assert_eq!((s.grouping.as_str(), s.theme.as_str(), s.preview_light_state.as_str()), ("Type", "Dark", "Night"));
    assert!(s.preview_floating);
    assert_eq!(
        s.preview_window,
        Some(WindowPlacement { x: -1200, y: 80, width: 900.25, height: 600.0, maximized: false })
    );
    assert_eq!(s.pinned, ["ar_standard", "zm_caf\u{e9}"]);
    assert_eq!(s.pinned_gdts, ["zm\\weapons.gdt"]);
    assert_eq!(s.bo3_root.as_deref(), Some("I:\\SteamLibrary\\steamapps\\common\\Call of Duty Black Ops III"));
    assert_eq!(s.clone_target.as_deref(), Some("usermap:zm_guns"));
    assert_eq!(s.sound_alias_file.as_deref(), Some("C:\\x\\a.csv"));
    assert_eq!(s.recent.len(), 2);
    assert_eq!(s.recent[0].name, "ar_standard");
    assert_eq!(s.recent[0].opened_utc.as_str(), "2026-10-10T19:15:35.5663906Z");
    assert_eq!(s.dock_heights.get("XANIM"), Some(180.0), "dock types are case-insensitive");
    assert_eq!(s.dock_heights.get("sound"), Some(96.5));
    assert_eq!(s.docks_collapsed, ["xanim"]);
    assert_eq!(s.last_update_check_utc.as_ref().map(Timestamp::as_str), Some("2026-10-10T19:15:35.5663906Z"));
    assert_eq!(s.last_seen_version.as_deref(), Some("0.4.4"));
}

#[test]
fn ap_set_12_a_used_0_4_4_file_writes_back_as_itself_plus_the_schema_version() {
    assert_eq!(to_json(&parse(USED_044).unwrap()), with_version(USED_044));
}

#[test]
fn ap_set_12_a_byte_order_mark_is_ignored() {
    assert!(parse(&format!("\u{feff}{DEFAULTS_044}")).is_ok());
}

#[test]
fn ap_set_12_missing_keys_take_the_defaults_and_null_counts_as_missing() {
    assert_eq!(parse("{}").unwrap(), UiSettings::default());
    let s = parse(
        r#"{"ExplorerWidth": 500, "Grouping": null, "Pinned": null, "SyncWithRadiant": null, "DockHeights": null}"#,
    )
    .unwrap();
    assert_eq!(s.explorer_width, 500.0);
    assert_eq!(s.grouping, "Gdt");
    assert!(s.pinned.is_empty() && s.sync_with_radiant && s.dock_heights.is_empty());
}

#[test]
fn ap_set_12_keys_are_case_sensitive_as_in_system_text_json() {
    let s = parse(r#"{"explorerWidth": 500}"#).unwrap();
    assert_eq!(s.explorer_width, EXPLORER_DEFAULT_WIDTH, "a lower-case key is not the property");
    assert!(s.extra.contains_key("explorerWidth"));
}

#[test]
fn ap_set_12_keys_this_version_does_not_know_survive_a_round_trip() {
    let s = parse(r#"{"ExplorerWidth": 300, "FutureThing": {"a": [1, 2]}, "SchemaVersion": 7}"#).unwrap();
    let text = to_json(&s);
    assert!(text.contains("\"FutureThing\""));
    let again = parse(&text).unwrap();
    assert_eq!(again.extra.get("FutureThing"), s.extra.get("FutureThing"));
    assert_eq!(again.schema_version, 7, "a newer file's version is not lowered");
}

#[test]
fn ap_set_fix_a_schema_version_is_written() {
    let text = to_json(&UiSettings::default());
    assert!(text.contains("\"SchemaVersion\": 1"));
    assert_eq!(parse(&text).unwrap().schema_version, SCHEMA_VERSION);
    // The old reader ignores it: it is one more key in an object it reads by name.
    assert!(parse(&to_json(&UiSettings { schema_version: 0, ..UiSettings::default() })).is_ok());
}

#[test]
fn ap_set_01_text_is_escaped_as_system_text_json_escapes_it() {
    let s = UiSettings {
        last_seen_version: Some("a+b <c> & 'd' \"e\" `f` caf\u{e9} \u{1F600}\tx".into()),
        ..UiSettings::default()
    };
    let text = to_json(&s);
    assert!(
        text.contains(
            r#""a\u002Bb \u003Cc\u003E \u0026 \u0027d\u0027 \u0022e\u0022 \u0060f\u0060 caf\u00E9 \uD83D\uDE00\tx""#
        ),
        "{text}"
    );
    assert_eq!(parse(&text).unwrap().last_seen_version, s.last_seen_version);
}

#[test]
fn ap_set_01_doubles_are_written_as_the_shortest_text() {
    let s = UiSettings {
        explorer_width: 0.1 + 0.2,
        right_column_width: 400.0,
        preview_pane_height: Some(250.5),
        ..UiSettings::default()
    };
    let text = to_json(&s);
    assert!(text.contains("\"ExplorerWidth\": 0.30000000000000004,"));
    assert!(text.contains("\"RightColumnWidth\": 400,"));
    assert!(text.contains("\"PreviewPaneHeight\": 250.5,"));
}

#[test]
fn ap_set_02_a_file_that_is_not_settings_is_damaged() {
    assert_eq!(parse(""), Err(ParseError::Empty));
    assert_eq!(parse(" \r\n"), Err(ParseError::Empty));
    assert_eq!(parse("null"), Err(ParseError::Null));
    for bad in [
        "{\"ExplorerWidth\": ",
        "[]",
        "42",
        "\"x\"",
        "{\"ExplorerWidth\": \"wide\"}",
        "{\"Pinned\": 3}",
        "{\"Recent\": [1]}",
    ] {
        assert!(matches!(parse(bad), Err(ParseError::Invalid(_))), "{bad}");
    }
}

#[test]
fn ap_set_01_dock_heights_keep_the_order_they_were_set_in() {
    let mut heights = DockHeights::default();
    heights.set("xanim", 180.0);
    heights.set("sound", 90.0);
    heights.set("XANIM", 200.0);
    assert_eq!(heights.iter().collect::<Vec<_>>(), [("xanim", 200.0), ("sound", 90.0)]);
    heights.remove("SOUND");
    assert_eq!(heights.len(), 1);
    // A key repeated ignoring case in a file: the later one wins.
    let s = parse(r#"{"DockHeights": {"a": 1, "A": 2}}"#).unwrap();
    assert_eq!(s.dock_heights.iter().collect::<Vec<_>>(), [("a", 2.0)]);
}

#[test]
fn ap_set_01_timestamps_are_written_like_system_text_json() {
    assert_eq!(Timestamp::from_system_time(UNIX_EPOCH).as_str(), "1970-01-01T00:00:00Z");
    let at = UNIX_EPOCH + Duration::new(1_700_000_000, 566_390_600);
    assert_eq!(Timestamp::from_system_time(at).as_str(), "2023-11-14T22:13:20.5663906Z");
    assert_eq!(
        Timestamp::from_system_time(UNIX_EPOCH + Duration::new(1_700_000_000, 500_000_000)).as_str(),
        "2023-11-14T22:13:20.5Z"
    );
    assert_eq!(Timestamp::from_system_time(UNIX_EPOCH - Duration::from_secs(1)).as_str(), "1969-12-31T23:59:59Z");
    assert_eq!(model::utc_stamp(at), "20231114-221320");
}

// ── AP-SET-13, AP-SET-09 ─────────────────────────────────────────────────────────────────────────────────────────

#[test]
fn ap_set_13_recent_moves_to_the_front_ignoring_case_and_caps_at_thirty() {
    let mut s = UiSettings::default();
    for i in 0..35 {
        s.push_recent(&format!("asset{i}"), Timestamp::from_text(format!("t{i}")));
    }
    assert_eq!(s.recent.len(), RECENT_MAX);
    assert_eq!(s.recent[0].name, "asset34");
    assert_eq!(s.recent[29].name, "asset5");
    s.push_recent("ASSET10", Timestamp::from_text("again"));
    assert_eq!(s.recent.len(), RECENT_MAX, "a copy is replaced, not added");
    assert_eq!((s.recent[0].name.as_str(), s.recent[0].opened_utc.as_str()), ("ASSET10", "again"));
    assert_eq!(s.recent.iter().filter(|r| r.name.eq_ignore_ascii_case("asset10")).count(), 1);
}

#[test]
fn ap_set_09_pane_sizes_are_restored_clamped() {
    let mut s = UiSettings { explorer_width: 100.0, right_column_width: 1000.0, ..UiSettings::default() };
    assert_eq!((s.restored_explorer_width(), s.restored_right_column_width()), (320.0, 900.0));
    // The left column has no cap of its own short of a damaged file's number: the window decides (layout::left_limits).
    s.explorer_width = 1000.0;
    s.right_column_width = 100.0;
    assert_eq!((s.restored_explorer_width(), s.restored_right_column_width()), (1000.0, 280.0));
    s.explorer_width = 1.0e9;
    assert_eq!(s.restored_explorer_width(), 4000.0);
    s.explorer_width = 400.0;
    assert_eq!(s.restored_explorer_width(), 400.0);
    s.explorer_width = f64::NAN;
    assert_eq!(s.restored_explorer_width(), 320.0);
}

#[test]
fn ap_set_09_the_preview_height_follows_the_column_at_16_9_until_one_is_saved() {
    let mut s = UiSettings::default();
    // 38 + 10 + (352 - 20) * 9 / 16 = 234.75
    assert_eq!(s.restored_preview_height(352.0), 235.0);
    // 48 + 112.5 = 160.5: halves round to even, as C#'s Math.Round does.
    assert_eq!(s.restored_preview_height(220.0), 160.0);
    // 48 + 45 = 93: a fitted height under the minimum is held at it.
    assert_eq!(s.restored_preview_height(100.0), 120.0);
    s.preview_pane_height = Some(50.0);
    assert_eq!(s.restored_preview_height(352.0), 120.0);
    s.preview_pane_height = Some(5000.0);
    assert_eq!(s.restored_preview_height(352.0), 1200.0);
    s.preview_pane_height = Some(333.0);
    assert_eq!(s.restored_preview_height(900.0), 333.0);
}

// ── AP-SET-03: where the files live ──────────────────────────────────────────────────────────────────────────────

fn env() -> DataEnv {
    DataEnv {
        app_data: Some(PathBuf::from(r"C:\Users\me\AppData\Roaming")),
        local_app_data: Some(PathBuf::from(r"C:\Users\me\AppData\Local")),
        ..DataEnv::default()
    }
}

#[test]
fn ap_set_03_a_non_release_build_defaults_to_the_apex_dev_folders() {
    assert_eq!(folder_name(true), "Apex");
    assert_eq!(folder_name(false), "Apex-dev");
    let dev = env().folders_named(folder_name(false)).unwrap();
    assert_eq!(dev.roaming, PathBuf::from(r"C:\Users\me\AppData\Roaming\Apex-dev"));
    assert_eq!(dev.local, PathBuf::from(r"C:\Users\me\AppData\Local\Apex-dev"));
    // This test build has debug assertions: it is a non-release build, so its own default is the dev folder.
    assert!(!is_release_build());
    assert_eq!(APP_FOLDER, "Apex-dev");
    assert_eq!(env().folders(), env().folders_named("Apex-dev"));
}

#[test]
fn ap_set_03_a_dev_build_says_where_its_settings_are() {
    assert_eq!(env().dev_build_note_for(true), None);
    assert_eq!(env().dev_build_note_for(false).as_deref(), Some(r"Dev build: settings in %LOCALAPPDATA%\Apex-dev"));
    let data = DataEnv { data_dir: Some(PathBuf::from(r"D:\h")), ..env() };
    assert_eq!(data.dev_build_note_for(false).as_deref(), Some(r"Dev build: settings in D:\h"));
    let both = DataEnv { settings_dir: Some(PathBuf::from(r"D:\s")), ..data };
    assert_eq!(both.dev_build_note_for(false).as_deref(), Some(r"Dev build: settings in D:\s"));
    assert!(env().dev_build_note().is_some(), "a test build is not a release build");
}

#[test]
fn ap_set_fix_a_dev_build_never_defaults_to_the_real_folders() {
    // Every default root of this (debug) build is the Apex-dev one.
    let e = env();
    let f = e.folders().unwrap();
    for dir in [&f.roaming, &f.local] {
        assert!(dir.ends_with("Apex-dev"), "{dir:?}");
    }
    let local = e.local_app_data.as_deref();
    for root in [
        crate::session::SessionEnv { local_app_data: e.local_app_data.clone(), ..Default::default() }.root(),
        crate::backup::BackupStore::default_root(None, local),
        Some(crate::crash::log_dir(&DataEnv::default(), None, Path::new("T"))),
    ] {
        let root = root.unwrap();
        assert!(root.components().any(|c| c.as_os_str() == "Apex-dev"), "{root:?}");
        assert!(root.components().all(|c| c.as_os_str() != "Apex"), "{root:?}");
    }
}

#[test]
fn ap_set_03_overrides_win_over_either_build_kind() {
    for release in [true, false] {
        let name = folder_name(release);
        let data = DataEnv { data_dir: Some(PathBuf::from(r"D:\h")), ..env() };
        let f = data.folders_named(name).unwrap();
        assert_eq!((f.roaming, f.local), (PathBuf::from(r"D:\h"), PathBuf::from(r"D:\h\local")));
        let settings = DataEnv { settings_dir: Some(PathBuf::from(r"D:\s")), ..data };
        let f = settings.folders_named(name).unwrap();
        assert_eq!((f.roaming, f.local), (PathBuf::from(r"D:\s"), PathBuf::from(r"D:\s")));
    }
}

#[test]
fn ap_set_03_files_live_under_appdata_apex() {
    let folders = env().folders_named(folder_name(true)).unwrap();
    assert_eq!(folders.roaming, PathBuf::from(r"C:\Users\me\AppData\Roaming\Apex"));
    assert_eq!(folders.local, PathBuf::from(r"C:\Users\me\AppData\Local\Apex"));
    assert_eq!(folders.settings_file(), PathBuf::from(r"C:\Users\me\AppData\Roaming\Apex\ui.json"));
    assert_eq!(env().mod_tools_data(), Some(PathBuf::from(r"C:\Users\me\AppData\Local\BO3ModTools")));
    assert_eq!(DataEnv::default().folders(), None, "no application data folder at all");
}

#[test]
fn ap_set_03_mock_and_no_persist_keep_no_files() {
    assert_eq!(DataEnv { force_mock: true, ..env() }.folders(), None);
    assert_eq!(DataEnv { no_persist: true, ..env() }.folders(), None);
}

#[test]
fn ap_set_03_a_settings_dir_keeps_the_file_even_in_a_mock_run() {
    let e = DataEnv { force_mock: true, no_persist: true, settings_dir: Some(PathBuf::from(r"D:\h")), ..env() };
    let folders = e.folders().unwrap();
    assert_eq!((folders.roaming, folders.local), (PathBuf::from(r"D:\h"), PathBuf::from(r"D:\h")));
}

#[test]
fn ap_set_data_dir_override_keeps_everything_inside_it() {
    let e = DataEnv { data_dir: Some(PathBuf::from(r"D:\dev")), ..env() };
    let folders = e.folders().unwrap();
    assert_eq!(folders.settings_file(), PathBuf::from(r"D:\dev\ui.json"));
    assert_eq!(folders.local, PathBuf::from(r"D:\dev\local"));
    assert_eq!(e.mod_tools_data(), Some(PathBuf::from(r"D:\dev\BO3ModTools")));
    // It is kept in mock runs too, and the harness variable still wins over it.
    assert!(DataEnv { force_mock: true, ..e.clone() }.folders().is_some());
    let both = DataEnv { settings_dir: Some(PathBuf::from(r"D:\h")), ..e };
    assert_eq!(both.folders().unwrap().roaming, PathBuf::from(r"D:\h"));
}

#[test]
fn ap_set_03_the_environment_is_read_in_from_system_only() {
    // Not a rule about the machine this runs on: only that the same fields come back the way the variables say.
    let e = DataEnv::from_system();
    assert_eq!(e.force_mock, std::env::var("APEX_FORCE_MOCK").is_ok_and(|v| v == "1"));
    assert_eq!(e.no_persist, std::env::var("APEX_NO_PERSIST").is_ok_and(|v| v == "1"));
}

// ── AP-SET-02: loading, and what the 0.4.4 handling lost ─────────────────────────────────────────────────────────

fn now() -> std::time::SystemTime {
    UNIX_EPOCH + Duration::new(1_700_000_000, 0)
}

#[test]
fn ap_set_02_a_missing_file_is_the_defaults() {
    let d = dir();
    let loaded = load(&d.path().join("ui.json"), now(), &NoWait);
    assert_eq!(loaded.outcome, LoadOutcome::Missing);
    assert_eq!(loaded.settings, UiSettings::default());
}

#[test]
fn ap_set_02_a_good_file_is_read() {
    let d = dir();
    let path = d.path().join("ui.json");
    fs::write(&path, USED_044).unwrap();
    let loaded = load(&path, now(), &NoWait);
    assert_eq!(loaded.outcome, LoadOutcome::Read);
    assert_eq!(loaded.settings.grouping, "Type");
    assert_eq!(read(&path), USED_044, "reading changes nothing");
}

#[test]
fn ap_set_fix_a_damaged_file_is_kept_and_the_backup_restored() {
    let d = dir();
    let path = d.path().join("ui.json");
    fs::write(&path, "{ \"ExplorerWidth\": ").unwrap();
    fs::write(d.path().join("ui.json.bak"), USED_044).unwrap();
    let loaded = load(&path, now(), &NoWait);
    let damaged = d.path().join("ui.json.corrupt-20231114-221320");
    assert!(
        matches!(&loaded.outcome, LoadOutcome::RestoredBackup { damaged: at, backup_saved: Some(_) } if *at == damaged)
    );
    assert_eq!(loaded.settings.pinned, ["ar_standard", "zm_caf\u{e9}"], "the backup's pins are back");
    assert_eq!(read(&damaged), "{ \"ExplorerWidth\": ", "the damaged file is kept as it was");
    assert!(!path.exists(), "the next save writes it again");
}

#[test]
fn ap_set_fix_a_damaged_file_with_no_backup_gives_defaults_and_is_kept() {
    let d = dir();
    let path = d.path().join("ui.json");
    fs::write(&path, "not json").unwrap();
    let loaded = load(&path, now(), &NoWait);
    let damaged = d.path().join("ui.json.corrupt-20231114-221320");
    assert_eq!(loaded.outcome, LoadOutcome::Damaged { damaged: damaged.clone() });
    assert_eq!(loaded.settings, UiSettings::default());
    assert_eq!(read(&damaged), "not json");
}

#[test]
fn ap_set_fix_a_damaged_backup_is_not_used() {
    let d = dir();
    let path = d.path().join("ui.json");
    fs::write(&path, "").unwrap();
    fs::write(d.path().join("ui.json.bak"), "also not json").unwrap();
    let loaded = load(&path, now(), &NoWait);
    assert!(matches!(loaded.outcome, LoadOutcome::Damaged { .. }));
    assert_eq!(loaded.settings, UiSettings::default());
}

#[test]
fn ap_set_fix_null_and_empty_files_count_as_damaged() {
    for text in ["", "null", "   \r\n"] {
        let d = dir();
        let path = d.path().join("ui.json");
        fs::write(&path, text).unwrap();
        assert!(matches!(load(&path, now(), &NoWait).outcome, LoadOutcome::Damaged { .. }), "{text:?}");
    }
}

#[test]
fn ap_set_fix_two_damaged_files_in_one_second_are_both_kept() {
    let d = dir();
    let path = d.path().join("ui.json");
    fs::write(&path, "first").unwrap();
    let first = load(&path, now(), &NoWait);
    fs::write(&path, "second").unwrap();
    let second = load(&path, now(), &NoWait);
    let (LoadOutcome::Damaged { damaged: a }, LoadOutcome::Damaged { damaged: b }) = (first.outcome, second.outcome)
    else {
        panic!("both damaged");
    };
    assert_ne!(a, b);
    assert_eq!((read(&a), read(&b)), ("first".to_owned(), "second".to_owned()));
}

#[cfg(windows)]
#[test]
fn ap_set_fix_a_locked_file_blocks_writes_for_the_session() {
    use std::os::windows::fs::OpenOptionsExt;
    let d = dir();
    let path = d.path().join("ui.json");
    fs::write(&path, USED_044).unwrap();
    // Another program holds the file with no sharing.
    let held = fs::OpenOptions::new().read(true).share_mode(0).open(&path).unwrap();
    let loaded = load(&path, now(), &NoWait);
    let blocked = loaded.outcome.writes_blocked().expect("blocked").clone();
    assert!(matches!(blocked.reason, BlockReason::Locked { .. }));
    assert_eq!(loaded.settings, UiSettings::default());

    let writer = SettingsWriter::spawn(path.clone(), Some(blocked), DEBOUNCE, None).unwrap();
    assert!(writer.writes_blocked().is_some());
    let result = writer.save_now(Arc::new(UiSettings { grouping: "Type".into(), ..UiSettings::default() }));
    assert!(matches!(result, Err(SaveError::Blocked(_))));
    drop(writer);
    drop(held);
    assert_eq!(read(&path), USED_044, "the locked file was never written over");
    assert!(!d.path().join("ui.json.bak").exists());
    // The next session reads it normally.
    assert_eq!(load(&path, now(), &NoWait).outcome, LoadOutcome::Read);
}

// ── AP-SET-07, AP-SET-04..06: the write ──────────────────────────────────────────────────────────────────────────

fn leftovers(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(folder)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".tmp"))
        .collect();
    names.sort();
    names
}

#[test]
fn ap_set_fix_a_write_is_atomic_and_keeps_the_previous_file_as_the_backup() {
    let d = dir();
    let path = d.path().join("sub").join("ui.json");
    let writer = SettingsWriter::spawn(path.clone(), None, DEBOUNCE, None).unwrap();
    writer.save_now(Arc::new(UiSettings { grouping: "Gdt".into(), ..UiSettings::default() })).unwrap();
    assert!(!path.with_file_name("ui.json.bak").exists(), "nothing to back up the first time");
    writer.save_now(Arc::new(UiSettings { grouping: "Type".into(), ..UiSettings::default() })).unwrap();
    writer.save_now(Arc::new(UiSettings { grouping: "Pinned".into(), ..UiSettings::default() })).unwrap();
    assert_eq!(parse(&read(&path)).unwrap().grouping, "Pinned");
    assert_eq!(parse(&read(&path.with_file_name("ui.json.bak"))).unwrap().grouping, "Type", "the last good save");
    assert!(leftovers(path.parent().unwrap()).is_empty(), "no temp file is left");
}

#[test]
fn ap_set_fix_a_file_damaged_while_running_never_replaces_the_backup() {
    let d = dir();
    let path = d.path().join("ui.json");
    let writer = SettingsWriter::spawn(path.clone(), None, DEBOUNCE, None).unwrap();
    writer.save_now(Arc::new(UiSettings { grouping: "Type".into(), ..UiSettings::default() })).unwrap();
    writer.save_now(Arc::new(UiSettings { grouping: "Pinned".into(), ..UiSettings::default() })).unwrap();
    fs::write(&path, "{ damaged by hand").unwrap();
    writer.save_now(Arc::new(UiSettings { grouping: "Gdt".into(), ..UiSettings::default() })).unwrap();
    assert_eq!(parse(&read(&path.with_file_name("ui.json.bak"))).unwrap().grouping, "Type");
    assert_eq!(parse(&read(&path)).unwrap().grouping, "Gdt");
}

#[test]
fn ap_set_fix_a_failed_write_leaves_the_target_and_no_temp_file() {
    let d = dir();
    // The target is a folder, so the swap fails after the temp file was written.
    let path = d.path().join("ui.json");
    fs::create_dir(&path).unwrap();
    assert!(write_atomic(&path, b"{}", None).is_err());
    assert!(path.is_dir());
    assert!(leftovers(d.path()).is_empty());
}

#[test]
fn ap_set_04_changes_are_batched_and_only_the_newest_is_written() {
    let d = dir();
    let path = d.path().join("ui.json");
    let (events, heard) = mpsc::channel();
    let writer = SettingsWriter::spawn(path.clone(), None, Duration::from_millis(200), Some(events)).unwrap();
    for width in [300.0, 310.0, 320.0] {
        writer.submit(Arc::new(UiSettings { explorer_width: width, ..UiSettings::default() }));
    }
    assert!(!path.exists(), "nothing is written while changes keep coming");
    assert_eq!(heard.recv_timeout(Duration::from_secs(5)).unwrap(), WriteEvent::Written { seq: 3 });
    assert_eq!(parse(&read(&path)).unwrap().explorer_width, 320.0);
    assert!(heard.recv_timeout(Duration::from_millis(400)).is_err(), "one write for the three changes");
}

#[test]
fn ap_set_04_each_change_restarts_the_wait() {
    let d = dir();
    let path = d.path().join("ui.json");
    let writer = SettingsWriter::spawn(path.clone(), None, Duration::from_millis(800), None).unwrap();
    let started = Instant::now();
    writer.submit(Arc::new(UiSettings::default()));
    pause(Duration::from_millis(300));
    writer.submit(Arc::new(UiSettings { explorer_width: 333.0, ..UiSettings::default() }));
    pause(Duration::from_millis(250));
    assert!(!path.exists(), "550 ms after the first change, 250 after the second: still waiting");
    for _ in 0..250 {
        if path.exists() {
            break;
        }
        pause(Duration::from_millis(20));
    }
    assert!(started.elapsed() >= Duration::from_millis(1000), "written 800 ms after the last change");
    assert_eq!(parse(&read(&path)).unwrap().explorer_width, 333.0);
}

#[test]
fn ap_set_04_the_default_wait_is_one_second() {
    assert_eq!(DEBOUNCE, Duration::from_secs(1));
}

#[test]
fn ap_set_05_a_write_straight_away_is_on_disk_when_it_returns() {
    let d = dir();
    let path = d.path().join("ui.json");
    let writer = SettingsWriter::spawn(path.clone(), None, Duration::from_secs(3600), None).unwrap();
    writer.save_now(Arc::new(UiSettings { bo3_root: Some("D:\\BO3".into()), ..UiSettings::default() })).unwrap();
    assert_eq!(parse(&read(&path)).unwrap().bo3_root.as_deref(), Some("D:\\BO3"));
}

#[test]
fn ap_set_06_closing_writes_what_is_pending() {
    let d = dir();
    let path = d.path().join("ui.json");
    let writer = SettingsWriter::spawn(path.clone(), None, Duration::from_secs(3600), None).unwrap();
    writer.submit(Arc::new(UiSettings { explorer_width: 410.0, ..UiSettings::default() }));
    assert!(!path.exists());
    writer.flush().unwrap();
    assert_eq!(parse(&read(&path)).unwrap().explorer_width, 410.0);
    writer.submit(Arc::new(UiSettings { explorer_width: 420.0, ..UiSettings::default() }));
    drop(writer);
    assert_eq!(parse(&read(&path)).unwrap().explorer_width, 420.0, "dropping the writer flushes");
}

#[test]
fn ap_set_06_a_flush_with_nothing_pending_writes_nothing() {
    let d = dir();
    let path = d.path().join("ui.json");
    let writer = SettingsWriter::spawn(path.clone(), None, DEBOUNCE, None).unwrap();
    writer.flush().unwrap();
    assert!(!path.exists());
}

#[test]
fn ap_set_04_a_failed_write_stays_pending_for_the_next_flush() {
    let d = dir();
    let path = d.path().join("ui.json");
    fs::create_dir(&path).unwrap();
    let (events, heard) = mpsc::channel();
    let writer = SettingsWriter::spawn(path.clone(), None, DEBOUNCE, Some(events)).unwrap();
    assert!(matches!(writer.save_now(Arc::new(UiSettings::default())), Err(SaveError::Io(_))));
    assert!(matches!(heard.recv().unwrap(), WriteEvent::Failed { seq: 1, .. }));
    fs::remove_dir(&path).unwrap();
    writer.flush().unwrap();
    assert!(path.is_file(), "the same snapshot was written once the folder was out of the way");
}

// ── the store ────────────────────────────────────────────────────────────────────────────────────────────────────

#[test]
fn ap_set_03_a_run_that_keeps_no_files_writes_none() {
    let store = SettingsStore::open(None, now(), &NoWait).unwrap();
    assert_eq!(store.settings(), &UiSettings::default());
    store.submit(Arc::new(UiSettings::default()));
    store.save_now(Arc::new(UiSettings::default())).unwrap();
    store.flush().unwrap();
}

#[test]
fn ap_set_03_the_store_loads_from_and_writes_to_the_data_dir() {
    let d = dir();
    let folders =
        DataEnv { data_dir: Some(d.path().to_owned()), force_mock: true, ..DataEnv::default() }.folders().unwrap();
    fs::write(folders.settings_file(), USED_044).unwrap();
    let store = SettingsStore::open(Some(&folders), now(), &NoWait).unwrap();
    assert_eq!(store.outcome(), &LoadOutcome::Read);
    assert_eq!(store.settings().theme, "Dark");
    store.save_now(Arc::new(UiSettings { theme: "Light".into(), ..store.settings().clone() })).unwrap();
    drop(store);
    assert_eq!(parse(&read(&folders.settings_file())).unwrap().theme, "Light");
    assert_eq!(
        read(&folders.settings_file().with_file_name("ui.json.bak")),
        USED_044,
        "0.4.4's file is the first backup"
    );
}

#[test]
fn extension_preferences_round_trip_by_id() {
    let mut saved = UiSettings::default();
    saved.disabled_extensions.insert("example".into());
    saved.recoil_provider = Some("other".into());
    let json = serde_json::to_string(&saved).unwrap();
    assert_eq!(serde_json::from_str::<UiSettings>(&json).unwrap(), saved);
}
