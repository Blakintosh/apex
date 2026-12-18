//! The `ui.json` model: Apex 0.4.4's `UiSettings` field for field (PascalCase keys, the same defaults), plus the
//! `SchemaVersion` this port adds. Keys this version doesn't know are kept and written back, so a newer Apex's file
//! survives an older one saving over it.

use std::time::{SystemTime, UNIX_EPOCH};

use serde::de::{MapAccess, Visitor};
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};

use crate::text::fold_key;

/// The schema this build writes. 0.4.4 wrote none, which reads as 0; nothing in the data changed between 0 and 1, so
/// there is no migration yet. A file with a higher number than this was written by a newer Apex: it is read, its
/// unknown keys are kept, and its number is not lowered.
pub const SCHEMA_VERSION: u32 = 1;

/// The most assets `Recent` holds (AP-SET-13).
pub const RECENT_MAX: usize = 30;

/// The left column's width on a fresh install and after a double-click on its splitter. The column holds the Preview
/// over the asset list over the Filters, as APE's does, so it starts wider than 0.4.4's 248 px Explorer.
pub const EXPLORER_DEFAULT_WIDTH: f64 = 420.0;
/// The left column's width is restored within this range (AP-SET-09): wide enough for the Filters' four rows, and
/// up to whatever the window leaves once the editor has its minimum (`layout::left_limits` holds that). The upper
/// end only keeps a damaged file's number sane: 0.4.4's 900 stopped the splitter dead on a wide monitor, where the
/// preview could have taken more.
pub const EXPLORER_WIDTH_RANGE: (f64, f64) = (320.0, 4000.0);
/// The right column's width is restored within this range (AP-SET-09).
pub const RIGHT_COLUMN_WIDTH_RANGE: (f64, f64) = (280.0, 900.0);
/// The docked preview's height is restored within this range (AP-SET-09).
pub const PREVIEW_HEIGHT_RANGE: (f64, f64) = (120.0, 1200.0);

/// A .NET `DateTime` as System.Text.Json writes one, kept as the text so a round trip is exact:
/// `2026-10-10T19:15:35.5663906Z`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Timestamp(String);

impl Timestamp {
    /// Wraps text as written, unchecked.
    #[must_use]
    pub fn from_text(text: impl Into<String>) -> Self {
        Self(text.into())
    }

    /// `DateTime.UtcNow` as System.Text.Json writes it: ticks of 100 ns, trailing zeros of the fraction dropped, `Z`.
    #[must_use]
    pub fn from_system_time(at: SystemTime) -> Self {
        let (seconds, nanos) = match at.duration_since(UNIX_EPOCH) {
            Ok(after) => (i64::try_from(after.as_secs()).unwrap_or(i64::MAX), after.subsec_nanos()),
            Err(before) => {
                let before = before.duration();
                let whole = i64::try_from(before.as_secs()).unwrap_or(i64::MAX);
                match before.subsec_nanos() {
                    0 => (-whole, 0),
                    n => (-whole - 1, 1_000_000_000 - n),
                }
            }
        };
        let (year, month, day) = civil_from_days(seconds.div_euclid(86_400));
        let of_day = seconds.rem_euclid(86_400);
        let mut text =
            format!("{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}", of_day / 3600, of_day / 60 % 60, of_day % 60);
        let ticks = nanos / 100;
        if ticks != 0 {
            text.push('.');
            text.push_str(format!("{ticks:07}").trim_end_matches('0'));
        }
        text.push('Z');
        Self(text)
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// `yyyyMMdd-HHmmss` in UTC, the stamp on a damaged file kept for recovery.
#[must_use]
pub(crate) fn utc_stamp(at: SystemTime) -> String {
    let seconds = at.duration_since(UNIX_EPOCH).map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX));
    let (year, month, day) = civil_from_days(seconds.div_euclid(86_400));
    let of_day = seconds.rem_euclid(86_400);
    format!("{year:04}{month:02}{day:02}-{:02}{:02}{:02}", of_day / 3600, of_day / 60 % 60, of_day % 60)
}

/// The date `days` after 1970-01-01 (Howard Hinnant's `civil_from_days`).
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let days = days + 719_468;
    let era = days.div_euclid(146_097);
    let day_of_era = days - era * 146_097;
    let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 { shifted_month + 3 } else { shifted_month - 9 };
    (year_of_era + era * 400 + i64::from(month <= 2), month, day)
}

/// One asset in `Recent`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct RecentEntry {
    pub name: String,
    pub opened_utc: Timestamp,
}

impl Default for RecentEntry {
    /// C#'s `DateTime` default, `0001-01-01T00:00:00`, for an entry written without a time.
    fn default() -> Self {
        Self { name: String::new(), opened_utc: Timestamp::from_text("0001-01-01T00:00:00") }
    }
}

/// A window's position (screen pixels) and size (DIPs) while not maximized, and whether it was maximized.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct WindowPlacement {
    pub x: i32,
    pub y: i32,
    pub width: f64,
    pub height: f64,
    pub maximized: bool,
}

/// The Explorer's Filters box as it was left: what each row's box holds and which rows are on (Name, Types, GDTs,
/// Values). New in the port; 0.4.4 started with the box empty every run.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct ExplorerFilters {
    pub name: String,
    pub types: String,
    pub gdts: String,
    pub values: String,
    /// Which rows are on, in the box's order.
    pub on: [bool; 4],
}

/// Asset type to dock height, keys compared ignoring case (C#'s `Dictionary(OrdinalIgnoreCase)`), kept in the order
/// they were first set.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DockHeights(Vec<(String, f64)>);

impl DockHeights {
    /// The height saved for `asset_type`.
    #[must_use]
    pub fn get(&self, asset_type: &str) -> Option<f64> {
        let key = fold_key(asset_type);
        self.0.iter().find(|(k, _)| fold_key(k) == key).map(|&(_, height)| height)
    }

    /// Saves a height; a type already there keeps its first spelling.
    pub fn set(&mut self, asset_type: &str, height: f64) {
        let key = fold_key(asset_type);
        match self.0.iter_mut().find(|(k, _)| fold_key(k) == key) {
            Some(slot) => slot.1 = height,
            None => self.0.push((asset_type.to_owned(), height)),
        }
    }

    /// Forgets the height saved for `asset_type`.
    pub fn remove(&mut self, asset_type: &str) {
        let key = fold_key(asset_type);
        self.0.retain(|(k, _)| fold_key(k) != key);
    }

    /// Every type and its height, in the order first set.
    pub fn iter(&self) -> impl Iterator<Item = (&str, f64)> {
        self.0.iter().map(|(k, v)| (k.as_str(), *v))
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl Serialize for DockHeights {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for (key, height) in &self.0 {
            map.serialize_entry(key, height)?;
        }
        map.end()
    }
}

impl<'de> Deserialize<'de> for DockHeights {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Heights;
        impl<'de> Visitor<'de> for Heights {
            type Value = DockHeights;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a map of asset type to height")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut access: A) -> Result<DockHeights, A::Error> {
                let mut heights = DockHeights::default();
                // A key repeated ignoring case replaces the earlier one, as the dictionary indexer does.
                while let Some((key, height)) = access.next_entry::<String, f64>()? {
                    heights.set(&key, height);
                }
                Ok(heights)
            }
        }
        deserializer.deserialize_map(Heights)
    }
}

/// Per-user workspace preferences: pane sizes and visibility, explorer grouping, pinned and recent assets. These are
/// conveniences, never asset data.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct UiSettings {
    pub explorer_width: f64,
    pub right_column_width: f64,
    /// The docked preview's height once the user has set one; `None` follows the column's width at 16:9.
    pub preview_pane_height: Option<f64>,
    pub explorer_visible: bool,
    pub inspector_visible: bool,
    /// The Explorer's grouping (`Gdt`, `Type`...); the app reads a value it doesn't know as `Gdt`.
    pub grouping: String,
    /// The theme: `System` follows Windows; the app reads a value it doesn't know as `System`.
    pub theme: String,
    /// The preview's lighting state for every preview (APE: QSettings `Preview/LightState`).
    pub preview_light_state: String,
    /// The preview is popped out to its own window.
    pub preview_floating: bool,
    // ── The Explorer's View options (issue #1). Each is written only when it differs from the default, so a 0.4.4
    // file writes back as itself (AP-SET-12). ──
    /// `Name` sorts A→Z with numbers in order; `File` keeps the order in the GDT file.
    #[serde(skip_serializing_if = "is_name")]
    pub explorer_sort: String,
    /// Assets sit in a folder per type inside each GDT; off, they sit straight under the GDT.
    #[serde(skip_serializing_if = "is_true")]
    pub explorer_type_folders: bool,
    /// A GDT's name beside each result of a search or a by-type listing.
    #[serde(skip_serializing_if = "is_true")]
    pub explorer_gdt_names: bool,
    /// The "stock" mark on an asset that overrides a stock one.
    #[serde(skip_serializing_if = "is_true")]
    pub explorer_stock_marks: bool,
    /// Ticks on the Explorer's scrollbar for changed rows and rows with problems.
    #[serde(skip_serializing_if = "is_true")]
    pub explorer_scroll_marks: bool,
    /// 24 px rows instead of 30.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub explorer_compact: bool,
    /// The search fields (Name, Type, GDT, Property, Only) stay open under the search box.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub explorer_search_fields: bool,
    /// Text size in percent (100 to 150): the whole UI zoomed, as a higher DPI would (issue #1).
    #[serde(skip_serializing_if = "is_hundred")]
    pub text_size: u32,
    /// The preview is turned off: nothing loads until it's on again (issue #1). Written only when on, so a 0.4.4 file
    /// writes back as itself (AP-SET-12).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub preview_off: bool,
    /// The 3D preview always draws the 8-bit sRGB picture, on an HDR display too. Off (the default), it draws for
    /// the display: HDR where Windows has HDR on, sRGB elsewhere. Written only when on.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub preview_sdr_output: bool,
    /// What the HDR preview shows SDR white at, in nits; `None` (the default) follows Windows' "SDR content
    /// brightness" for the display.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview_hdr_white: Option<u32>,
    /// Where that window was; `None`: not placed yet.
    pub preview_window: Option<WindowPlacement>,
    /// Pinned assets, by name.
    pub pinned: Vec<String>,
    /// GDTs (by full relative name) pinned to the top of the Explorer's GDT tree.
    pub pinned_gdts: Vec<String>,
    /// The Black Ops III folder chosen with Locate...; tried before detection on every launch.
    pub bo3_root: Option<String>,
    /// `stocklib.exe`, when it isn't where the install keeps it or named by `STOCKLIB_PATH`.
    pub stocklib_path: Option<String>,
    #[serde(skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub disabled_extensions: std::collections::BTreeSet<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recoil_provider: Option<String>,
    /// The map or mod the last local copy of a stock asset went into (`usermap:zm_guns`); offered first next time.
    pub clone_target: Option<String>,
    /// The soundalias CSV the last local copy of a stock sound went into (full path); offered first next time.
    pub sound_alias_file: Option<String>,
    /// Newest first, at most [`RECENT_MAX`].
    pub recent: Vec<RecentEntry>,
    /// The height of the dock under an asset's preview, per asset type (the xanim's notetracks dock).
    pub dock_heights: DockHeights,
    /// Asset types whose dock is folded to its transport row.
    pub docks_collapsed: Vec<String>,
    /// When the automatic update check last ran; it runs at most once a day.
    pub last_update_check_utc: Option<Timestamp>,
    /// The version whose What's new has been shown.
    pub last_seen_version: Option<String>,
    /// Tell Radiant and other tools about changes (APE's "Sync changes with Radiant and other applications").
    pub sync_with_radiant: bool,
    /// Where the main window was when it closed (AP-WIN-12, new in the port: 0.4.4 always opened it 1600 × 1000
    /// centred). Written only once there is one, so a default file is 0.4.4's byte for byte.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub main_window: Option<WindowPlacement>,
    /// The xmodel an xanim's preview uses as viewhands when nothing else names them (Settings, Preview; new in the
    /// port). Written only once there is one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_viewhands: Option<String>,
    /// The default comes before the weapon's `handModel` (on, the default), or after it. Written only when off.
    #[serde(skip_serializing_if = "is_true")]
    pub prefer_default_viewhands: bool,
    /// Text is smoothed in grayscale (on, the default), not with Windows' ClearType, whose colour fringes assume an
    /// RGB-stripe LCD and look grainy on OLED panels (Settings, Display; new in the port). Written only when off.
    #[serde(skip_serializing_if = "is_true")]
    pub grayscale_text: bool,
    /// What a material is previewed on (`Cube`, `Plane`...; APE's Shape menu; new in the port, 0.4.4 drew a sphere).
    /// Written only once chosen; the app reads a value it doesn't know as `Sphere`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview_shape: Option<String>,
    /// The SSI lighting the preview instead of a lighting state (its sky's light baked by Apex; new in the port).
    /// Written only while one is chosen.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview_sky: Option<String>,
    /// How much the preview's sky is blurred behind the model, 0 (off, the default) to 1 (View, Preview rendering;
    /// new in the port). Written only when on, in whole percents; the app clamps what it reads.
    #[serde(skip_serializing_if = "is_zero", serialize_with = "write_fraction")]
    pub preview_skybox_blur: f32,
    /// What the preview shows behind the model instead of the skybox: `Studio` or `Solid` (View, Preview rendering;
    /// new in the port). Written only while it isn't the skybox, the default; the app reads a value it doesn't know
    /// as the skybox.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview_background: Option<String>,
    /// The Solid background's grey, a display level from 0 (black) (View, Preview rendering; new in the port).
    /// Written only once chosen, in whole percents; the app clamps what it reads.
    #[serde(skip_serializing_if = "is_unset_fraction", serialize_with = "write_some_fraction")]
    pub preview_background_shade: Option<f32>,
    /// The Studio background's floor has a faint grid (View, Preview rendering; new in the port). Written only when
    /// on.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub preview_studio_grid: bool,
    /// A preview that takes a while to load shows the animated loader (on, the default); off, only the words
    /// "Loading…" (View, Preview rendering; new in the port). Written only when off.
    #[serde(skip_serializing_if = "is_true")]
    pub preview_loader_animated: bool,
    /// The Explorer's Filters box as it was left (new in the port). Written only once there is one; without it the
    /// boxes start empty and every row off.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub explorer_filters: Option<ExplorerFilters>,
    /// The schema the file was written with (0: 0.4.4's, which wrote none). Written as at least [`SCHEMA_VERSION`].
    pub schema_version: u32,
    /// Keys this version doesn't know, written back as they were.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for UiSettings {
    fn default() -> Self {
        Self {
            explorer_width: EXPLORER_DEFAULT_WIDTH,
            right_column_width: 352.0,
            preview_pane_height: None,
            explorer_visible: true,
            inspector_visible: true,
            grouping: "Gdt".to_owned(),
            theme: "System".to_owned(),
            preview_light_state: "Morning".to_owned(),
            preview_floating: false,
            preview_off: false,
            preview_sdr_output: false,
            preview_hdr_white: None,
            text_size: 100,
            explorer_sort: "Name".to_owned(),
            explorer_type_folders: true,
            explorer_gdt_names: true,
            explorer_stock_marks: true,
            explorer_scroll_marks: true,
            explorer_compact: false,
            explorer_search_fields: false,
            preview_window: None,
            pinned: Vec::new(),
            pinned_gdts: Vec::new(),
            bo3_root: None,
            stocklib_path: None,
            disabled_extensions: Default::default(),
            recoil_provider: None,
            clone_target: None,
            sound_alias_file: None,
            recent: Vec::new(),
            dock_heights: DockHeights::default(),
            docks_collapsed: Vec::new(),
            last_update_check_utc: None,
            last_seen_version: None,
            sync_with_radiant: true,
            main_window: None,
            default_viewhands: None,
            prefer_default_viewhands: true,
            grayscale_text: true,
            preview_shape: None,
            preview_sky: None,
            preview_skybox_blur: 0.0,
            preview_background: None,
            preview_background_shade: None,
            preview_studio_grid: false,
            preview_loader_animated: true,
            explorer_filters: None,
            schema_version: 0,
            extra: Map::new(),
        }
    }
}

impl UiSettings {
    /// Opening an asset moves its name to the front of `Recent` (ignoring case), at `now`, capped at [`RECENT_MAX`]
    /// (AP-SET-13). The caller never records a stock asset.
    pub fn push_recent(&mut self, name: &str, now: Timestamp) {
        let key = fold_key(name);
        self.recent.retain(|r| fold_key(&r.name) != key);
        self.recent.insert(0, RecentEntry { name: name.to_owned(), opened_utc: now });
        self.recent.truncate(RECENT_MAX);
    }

    /// The Explorer's width as the window restores it.
    #[must_use]
    pub fn restored_explorer_width(&self) -> f64 {
        clamp(self.explorer_width, EXPLORER_WIDTH_RANGE)
    }

    /// The right column's width as the window restores it.
    #[must_use]
    pub fn restored_right_column_width(&self) -> f64 {
        clamp(self.right_column_width, RIGHT_COLUMN_WIDTH_RANGE)
    }

    /// The docked preview's height as the window restores it, for a right column `column_width` wide: the saved one,
    /// else the render at 16:9 under the pane's 38 px header, inset 10 px on every other side. Clamped to
    /// [`PREVIEW_HEIGHT_RANGE`]. C#'s `Math.Round` rounds halves to even, and so does this.
    #[must_use]
    pub fn restored_preview_height(&self, column_width: f64) -> f64 {
        const HEADER: f64 = 38.0;
        const INSET: f64 = 10.0;
        let fitted = (HEADER + INSET + (column_width - 2.0 * INSET) * 9.0 / 16.0).round_ties_even();
        clamp(self.preview_pane_height.unwrap_or(fitted), PREVIEW_HEIGHT_RANGE)
    }
}

fn is_true(v: &bool) -> bool {
    *v
}

/// `Math.Clamp` for doubles; a NaN becomes the lower bound here, so no pane gets a NaN size.
fn clamp(value: f64, (min, max): (f64, f64)) -> f64 {
    if value.is_nan() { min } else { value.clamp(min, max) }
}

#[allow(clippy::trivially_copy_pass_by_ref, reason = "serde's skip_serializing_if passes a reference")]
fn is_hundred(v: &u32) -> bool {
    *v == 100
}

fn is_name(v: &str) -> bool {
    v == "Name"
}

#[allow(clippy::trivially_copy_pass_by_ref, reason = "serde's skip_serializing_if passes a reference")]
fn is_zero(v: &f32) -> bool {
    // Nothing, or not a number: both are "off".
    v.is_nan() || *v <= 0.0
}

/// A fraction as a double in whole percents, so 0.37 is written `0.37` and 1 is `1`, as System.Text.Json writes them.
#[allow(clippy::trivially_copy_pass_by_ref, reason = "serde's serialize_with passes a reference")]
fn write_fraction<S: serde::Serializer>(v: &f32, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_f64((f64::from(*v) * 100.0).round() / 100.0)
}

/// Nothing chosen, or not a number: neither is written.
#[allow(clippy::ref_option, reason = "serde's skip_serializing_if passes a reference")]
fn is_unset_fraction(v: &Option<f32>) -> bool {
    v.is_none_or(f32::is_nan)
}

/// A chosen fraction, as [`write_fraction`] writes one (only called with one: see [`is_unset_fraction`]).
#[allow(clippy::ref_option, reason = "serde's serialize_with passes a reference")]
fn write_some_fraction<S: serde::Serializer>(v: &Option<f32>, serializer: S) -> Result<S::Ok, S::Error> {
    match v {
        Some(v) => write_fraction(v, serializer),
        None => serializer.serialize_none(),
    }
}
