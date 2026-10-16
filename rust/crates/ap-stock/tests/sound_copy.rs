//! AP-SND-21..28: copying a stock sound into `sound_assets` with its alias rows, undoing it, the temp wavs a preview
//! plays, and `gdtdb /update`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod support;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use ap_stock::{
    CancelToken, ProgressHandler, SoundCopyError, SoundExportRequest, StockBackend, StockError, StockProgress, StockSoundCopyPlan,
    StockSoundExport, StockSoundPreview, read_csv, sound_copy_problems, storage_column,
};
use serde_json::json;
use support::FakeHelper;

/// A backend that writes the file a sound export names, like the helper does.
#[derive(Default)]
struct Writer {
    calls: Mutex<Vec<SoundExportRequest>>,
    fail_variant: Option<i32>,
    skip_writing: bool,
    write_elsewhere: Option<PathBuf>,
}

impl StockBackend for Writer {
    fn deps(&self, _: &ap_stock::DepsRequest, _: &CancelToken) -> Result<ap_stock::StockDeps, StockError> {
        Err(StockError::helper("-"))
    }
    fn extract(&self, _: &ap_stock::StockExtractRequest, _: Option<ProgressHandler>, _: &CancelToken) -> Result<ap_stock::StockExtractResult, StockError> {
        Err(StockError::helper("-"))
    }
    fn undo(&self, _: &str, _: &CancelToken) -> Result<ap_stock::StockUndoResult, StockError> {
        Err(StockError::helper("-"))
    }
    fn describe(&self, _: &str, _: &str, _: Option<&str>, _: &CancelToken) -> Result<ap_stock::StockDescription, StockError> {
        Err(StockError::helper("-"))
    }
    fn sound_export(&self, request: &SoundExportRequest, _: &CancelToken) -> Result<StockSoundExport, StockError> {
        self.calls.lock().unwrap().push(request.clone());
        if self.fail_variant == Some(request.variant) {
            return Err(StockError::helper("the zone could not be read"));
        }
        let target = self.write_elsewhere.clone().unwrap_or_else(|| PathBuf::from(&request.out_path));
        let bytes = if request.format == "wav" { vec![0u8; 100] } else { b"fLaC-bank-stream".to_vec() };
        if !self.skip_writing {
            std::fs::write(&target, &bytes).unwrap();
        }
        Ok(StockSoundExport {
            path: if self.write_elsewhere.is_some() { target.to_string_lossy().into_owned() } else { request.out_path.clone() },
            format: request.format.clone(),
            zone: request.zone.clone().unwrap_or_default(),
            bank: String::new(),
            file: String::new(),
            variant: request.variant,
            variants: 2,
            bytes: i64::try_from(bytes.len()).unwrap(),
            duration_ms: 100,
            channels: 2,
            rate: 48000,
        })
    }
}

struct Site {
    _dir: tempfile::TempDir,
    assets: PathBuf,
    csv: PathBuf,
}

fn site() -> Site {
    let dir = tempfile::tempdir().unwrap();
    let assets = dir.path().join("sound_assets");
    std::fs::create_dir_all(&assets).unwrap();
    let csv = dir.path().join("aliases").join("mine.csv");
    Site { _dir: dir, assets, csv }
}

fn plan(site: &Site, variants: &[i32]) -> StockSoundCopyPlan {
    StockSoundCopyPlan {
        alias: "wpn_bow_fire".into(),
        zone: "zm_castle".into(),
        storage: "primed".into(),
        looping: false,
        variants: variants.to_vec(),
        sound_assets_dir: site.assets.clone(),
        csv_path: site.csv.clone(),
    }
}

fn write_csv(site: &Site, bytes: &[u8]) {
    std::fs::create_dir_all(site.csv.parent().unwrap()).unwrap();
    std::fs::write(&site.csv, bytes).unwrap();
}

fn copy(backend: &Writer, plan: &StockSoundCopyPlan) -> Result<ap_stock::StockSoundCopyResult, SoundCopyError> {
    ap_stock::copy_sound(backend, plan, None, &CancelToken::new())
}

// ── The plan ────────────────────────────────────────────────────────────

#[test]
fn ap_snd_25_one_variant_is_one_file_and_several_are_numbered() {
    let s = site();
    let one = plan(&s, &[0]);
    assert_eq!(one.file_name(0), "wpn_bow_fire.flac");
    assert_eq!(one.file_spec(0), "stock\\zm_castle\\wpn_bow_fire.flac");
    assert_eq!(one.folder_relative(), "stock\\zm_castle");
    assert_eq!(one.full_path(0), s.assets.join("stock\\zm_castle\\wpn_bow_fire.flac"));
    let many = plan(&s, &[0, 3, 11]);
    assert_eq!(many.file_name(3), "wpn_bow_fire_03.flac");
    assert_eq!(many.file_name(11), "wpn_bow_fire_11.flac");
}

#[test]
fn ap_snd_25_names_become_safe_file_names() {
    assert_eq!(ap_stock::safe_name("wpn/bow fire.v2-x_y"), "wpn_bow_fire_v2-x_y");
    assert_eq!(ap_stock::safe_name(""), "_");
    assert_eq!(ap_stock::safe_name("é"), "_");
}

#[test]
fn ap_snd_25_a_clean_plan_has_no_problems() {
    let s = site();
    assert!(sound_copy_problems(&plan(&s, &[0, 1])).is_empty());
}

#[test]
fn ap_snd_25_problems_block_the_copy_in_the_dialogs_words() {
    let s = site();
    let mut p = plan(&s, &[]);
    assert_eq!(sound_copy_problems(&p), ["There is no variant to copy."]);
    p.variants = vec![0, 0];
    assert_eq!(sound_copy_problems(&p), ["The variants to copy are not valid."]);
    p.variants = vec![-1];
    assert_eq!(sound_copy_problems(&p), ["The variants to copy are not valid."]);
    p.variants = vec![0];
    p.csv_path = s.assets.join("aliases.txt");
    assert_eq!(sound_copy_problems(&p), ["The alias file has to be a .csv."]);
}

#[test]
fn ap_snd_25_a_csv_without_the_soundalias_columns_is_not_one() {
    let s = site();
    write_csv(&s, b"Name,Volume\r\nx,1\r\n");
    assert_eq!(
        sound_copy_problems(&plan(&s, &[0])),
        ["mine.csv isn't a soundalias file: it has no Storage, FileSpec, Looping column."]
    );
    write_csv(&s, b"");
    assert_eq!(
        sound_copy_problems(&plan(&s, &[0])),
        ["mine.csv isn't a soundalias file: it has no Name, Storage, FileSpec, Looping column."]
    );
}

#[test]
fn ap_snd_25_an_alias_the_csv_defines_already_blocks_the_copy_ignoring_case() {
    let s = site();
    write_csv(&s, b"Name,Storage,FileSpec,Looping\r\nWPN_BOW_FIRE,loaded,x.wav,nonlooping\r\n");
    assert_eq!(sound_copy_problems(&plan(&s, &[0])), ["mine.csv already defines wpn_bow_fire."]);
    write_csv(&s, b"name , storage,filespec,looping\r\n#wpn_bow_fire,comment row\r\nother,loaded,x.wav,nonlooping\r\n");
    assert!(sound_copy_problems(&plan(&s, &[0])).is_empty(), "headers match ignoring case and spaces; comment rows are skipped");
}

#[test]
fn ap_snd_25_a_file_already_there_blocks_the_copy_and_is_named() {
    let s = site();
    let p = plan(&s, &[0, 1]);
    std::fs::create_dir_all(p.full_path(1).parent().unwrap()).unwrap();
    std::fs::write(p.full_path(1), "mine").unwrap();
    assert_eq!(sound_copy_problems(&p), ["stock\\zm_castle\\wpn_bow_fire_01.flac already exists in sound_assets."]);
}

#[test]
fn ap_snd_25_the_rows_are_previewed_as_they_will_be_written() {
    let s = site();
    assert_eq!(
        ap_stock::preview_rows(&plan(&s, &[0, 1])),
        [
            "wpn_bow_fire,streamed,stock\\zm_castle\\wpn_bow_fire_00.flac,nonlooping,bus_fx",
            "wpn_bow_fire,streamed,stock\\zm_castle\\wpn_bow_fire_01.flac,nonlooping,bus_fx",
        ]
    );
    write_csv(&s, b"Volume,Looping,Name,Extra,Storage,FileSpec\r\n");
    let mut looping = plan(&s, &[2]);
    looping.looping = true;
    looping.storage = "unknown".into();
    assert_eq!(
        ap_stock::preview_rows(&looping),
        [",looping,wpn_bow_fire,,loaded,stock\\zm_castle\\wpn_bow_fire.flac"],
        "an existing CSV's own columns; Bus has no column there, so it is not written"
    );
}

#[test]
fn ap_snd_27_the_storage_column_maps_streaming_words() {
    assert_eq!(storage_column("streamed"), "streamed");
    assert_eq!(storage_column("primed"), "streamed");
    assert_eq!(storage_column("loaded"), "loaded");
    assert_eq!(storage_column("unknown"), "loaded");
}

// ── The CSV reader ──────────────────────────────────────────────────────

#[test]
fn ap_snd_27_csv_cells_may_hold_commas_quotes_and_line_breaks() {
    let (header, rows) = read_csv("A,B\r\n\"x,1\",\"say \"\"hi\"\"\"\r\n\"line\nbreak\",z\r\n\r\n#comment,skipped\r\nlast,row");
    assert_eq!(header, ["A", "B"]);
    assert_eq!(rows, [vec!["x,1", "say \"hi\""], vec!["line\nbreak", "z"], vec!["last", "row"]]);
    assert_eq!(read_csv(""), (vec![], vec![]));
}

// ── Writing ─────────────────────────────────────────────────────────────

#[test]
fn ap_snd_27_a_new_csv_gets_the_header_and_crlf_rows_and_the_audio_lands_in_stock_zone() {
    let s = site();
    let backend = Writer::default();
    let steps = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&steps);
    let progress: ProgressHandler = Arc::new(move |p: StockProgress| sink.lock().unwrap().push(p));
    let result = ap_stock::copy_sound(&backend, &plan(&s, &[0, 1]), Some(&progress), &CancelToken::new()).unwrap();

    assert!(result.csv_created);
    let text = std::fs::read_to_string(&s.csv).unwrap();
    assert_eq!(
        text,
        "Name,Storage,FileSpec,Looping,Bus\r\n\
         wpn_bow_fire,streamed,stock\\zm_castle\\wpn_bow_fire_00.flac,nonlooping,bus_fx\r\n\
         wpn_bow_fire,streamed,stock\\zm_castle\\wpn_bow_fire_01.flac,nonlooping,bus_fx\r\n"
    );
    assert_eq!(result.appended, text.as_bytes(), "the whole file, since the copy created it");
    assert_eq!(result.rows.len(), 2);
    assert_eq!(result.files, [s.assets.join("stock\\zm_castle\\wpn_bow_fire_00.flac"), s.assets.join("stock\\zm_castle\\wpn_bow_fire_01.flac")]);
    assert_eq!(std::fs::read(&result.files[0]).unwrap(), b"fLaC-bank-stream", "the bank's stream, untouched");
    assert_eq!(result.bytes, 32);
    assert_eq!(result.dirs_created, [s.assets.join("stock"), s.assets.join("stock\\zm_castle")], "outer folder first");

    let calls = backend.calls.lock().unwrap();
    assert_eq!(calls[0].format, "flac");
    assert_eq!(calls[0].zone.as_deref(), Some("zm_castle"));
    let steps = steps.lock().unwrap();
    let said: Vec<(&str, i32, i32)> = steps.iter().map(|p| (p.what.as_str(), p.done, p.total)).collect();
    assert_eq!(
        said,
        [("wpn_bow_fire_00.flac", 0, 2), ("wpn_bow_fire_01.flac (reading the zone)", 1, 2), ("Adding the alias rows", 2, 2)]
    );
}

#[test]
fn ap_snd_27_an_existing_csv_keeps_every_byte_and_its_line_ending() {
    let s = site();
    let original = b"\xEF\xBB\xBFName,Storage,FileSpec,Looping,Comment\n# a comment row\nold_one,loaded,old.wav,nonlooping,keep me";
    write_csv(&s, original);
    let result = copy(&Writer::default(), &plan(&s, &[0])).unwrap();
    assert!(!result.csv_created);
    let after = std::fs::read(&s.csv).unwrap();
    assert!(after.starts_with(original), "nothing before the appended rows changed, BOM included");
    assert_eq!(
        String::from_utf8(after[original.len()..].to_vec()).unwrap(),
        "\nwpn_bow_fire,streamed,stock\\zm_castle\\wpn_bow_fire.flac,nonlooping,\n",
        "a newline first (the file had none at its end), LF as the file uses, the Comment column empty"
    );
    assert_eq!(result.appended, after[original.len()..].to_vec());
}

#[test]
fn ap_snd_27_a_csv_ending_in_crlf_gets_the_rows_straight_after_in_crlf() {
    let s = site();
    write_csv(&s, b"Name,Storage,FileSpec,Looping\r\nold,loaded,o.wav,nonlooping\r\n");
    copy(&Writer::default(), &plan(&s, &[0])).unwrap();
    let text = std::fs::read_to_string(&s.csv).unwrap();
    assert_eq!(text, "Name,Storage,FileSpec,Looping\r\nold,loaded,o.wav,nonlooping\r\nwpn_bow_fire,streamed,stock\\zm_castle\\wpn_bow_fire.flac,nonlooping\r\n");
}

#[test]
fn ap_snd_27_a_looping_loaded_sound_says_so_and_cells_with_commas_are_quoted() {
    let s = site();
    let mut p = plan(&s, &[0]);
    p.alias = "a,b\"c".into();
    p.storage = "loaded".into();
    p.looping = true;
    let rows = ap_stock::preview_rows(&p);
    assert_eq!(rows, ["\"a,b\"\"c\",loaded,stock\\zm_castle\\a_b_c.flac,looping,bus_fx"]);
}

#[test]
fn ap_snd_27_a_failure_part_way_takes_back_what_that_run_wrote() {
    let s = site();
    let backend = Writer { fail_variant: Some(1), ..Writer::default() };
    let error = copy(&backend, &plan(&s, &[0, 1])).unwrap_err();
    assert_eq!(error.to_string(), "the zone could not be read");
    assert!(!s.assets.join("stock").exists(), "the first file and both folders are gone");
    assert!(!s.csv.exists(), "no rows were added");
}

#[test]
fn ap_snd_27_a_helper_that_wrote_no_file_fails_the_copy_in_words() {
    let s = site();
    let backend = Writer { skip_writing: true, ..Writer::default() };
    let error = copy(&backend, &plan(&s, &[0])).unwrap_err();
    assert_eq!(error.to_string(), "The helper did not write wpn_bow_fire.flac.");
    assert!(!s.assets.join("stock").exists());
}

#[test]
fn ap_snd_27_nothing_is_written_when_a_check_fails() {
    let s = site();
    write_csv(&s, b"Name,Storage,FileSpec,Looping\r\nwpn_bow_fire,loaded,x,nonlooping\r\n");
    let before = std::fs::read(&s.csv).unwrap();
    let backend = Writer::default();
    let error = copy(&backend, &plan(&s, &[0])).unwrap_err();
    assert!(matches!(error, SoundCopyError::Refused(_)));
    assert_eq!(error.to_string(), "mine.csv already defines wpn_bow_fire.");
    assert!(backend.calls.lock().unwrap().is_empty());
    assert_eq!(std::fs::read(&s.csv).unwrap(), before);
}

#[test]
fn ap_snd_27_cancelling_between_variants_takes_back_the_run() {
    let s = site();
    let cancel = CancelToken::new();
    let hook = cancel.clone();
    let progress: ProgressHandler = Arc::new(move |p: StockProgress| {
        if p.done == 0 {
            hook.cancel();
        }
    });
    let error = ap_stock::copy_sound(&Writer::default(), &plan(&s, &[0, 1]), Some(&progress), &cancel).unwrap_err();
    assert!(matches!(error, SoundCopyError::Stock(StockError::Cancelled)));
    assert!(!s.assets.join("stock").exists());
}

// ── Undo ────────────────────────────────────────────────────────────────

#[test]
fn ap_snd_28_undo_removes_the_files_the_folders_and_a_csv_the_copy_made() {
    let s = site();
    let result = copy(&Writer::default(), &plan(&s, &[0, 1])).unwrap();
    let undone = ap_stock::undo_sound_copy(&result);
    assert_eq!((undone.files_removed, undone.dirs_removed, undone.rows_removed, undone.csv_deleted), (2, 2, true, true));
    assert!(undone.kept.is_empty());
    assert!(!s.assets.join("stock").exists() && !s.csv.exists());
    assert!(s.csv.parent().unwrap().exists(), "the folder the user had is left alone");
}

#[test]
fn ap_snd_28_undo_restores_an_existing_csv_byte_for_byte() {
    let s = site();
    let original = b"Name,Storage,FileSpec,Looping\r\nold,loaded,o.wav,nonlooping".to_vec();
    write_csv(&s, &original);
    let result = copy(&Writer::default(), &plan(&s, &[0])).unwrap();
    assert_ne!(std::fs::read(&s.csv).unwrap(), original);
    let undone = ap_stock::undo_sound_copy(&result);
    assert!(undone.rows_removed && !undone.csv_deleted);
    assert_eq!(std::fs::read(&s.csv).unwrap(), original);
}

#[test]
fn ap_snd_28_undo_keeps_a_csv_the_user_has_edited_and_says_so() {
    let s = site();
    write_csv(&s, b"Name,Storage,FileSpec,Looping\r\nold,loaded,o.wav,nonlooping\r\n");
    let result = copy(&Writer::default(), &plan(&s, &[0])).unwrap();
    let edited = std::fs::read_to_string(&s.csv).unwrap().replace("streamed", "loaded");
    std::fs::write(&s.csv, &edited).unwrap();
    let undone = ap_stock::undo_sound_copy(&result);
    assert!(!undone.rows_removed);
    assert_eq!(undone.kept, ["mine.csv has changed since the copy, so its rows stay."]);
    assert_eq!(std::fs::read_to_string(&s.csv).unwrap(), edited);
    assert_eq!(undone.files_removed, 1, "the audio still goes");
}

#[test]
fn ap_snd_28_a_csv_the_copy_made_is_kept_when_someone_added_to_it_since() {
    let s = site();
    let result = copy(&Writer::default(), &plan(&s, &[0])).unwrap();
    let mut grown = std::fs::read(&s.csv).unwrap();
    grown.extend_from_slice(b"mine,loaded,m.wav,nonlooping\r\n");
    std::fs::write(&s.csv, &grown).unwrap();
    let undone = ap_stock::undo_sound_copy(&result);
    assert!(undone.rows_removed && !undone.csv_deleted);
    assert_eq!(std::fs::read(&s.csv).unwrap(), b"mine,loaded,m.wav,nonlooping\r\n", "only this copy's bytes are taken out");
}

#[test]
fn ap_snd_28_a_folder_with_something_else_in_it_stays() {
    let s = site();
    let result = copy(&Writer::default(), &plan(&s, &[0])).unwrap();
    std::fs::write(s.assets.join("stock\\zm_castle\\mine.flac"), "mine").unwrap();
    let undone = ap_stock::undo_sound_copy(&result);
    assert_eq!((undone.files_removed, undone.dirs_removed), (1, 0));
    assert!(s.assets.join("stock\\zm_castle\\mine.flac").exists());
}

// ── AP-SND-21: hearing a sound ──────────────────────────────────────────

#[test]
fn ap_snd_21_the_wav_goes_to_the_session_folder_named_alias_zone_variant() {
    let temp = tempfile::tempdir().unwrap();
    let folder = StockSoundPreview::session_folder(temp.path(), 4242);
    assert_eq!(folder, temp.path().join("apex-stock-sounds").join("4242"));
    let backend = Arc::new(Writer::default());
    let preview = StockSoundPreview::new(backend.clone(), folder.clone());
    let path = preview.export("wpn/bow fire", Some("zm_castle"), 3, &CancelToken::new()).unwrap();
    assert_eq!(path, folder.join("wpn_bow_fire_zm_castle_3.wav"));
    assert!(path.is_file());
    let any = preview.export("wpn_a", None, 0, &CancelToken::new()).unwrap();
    assert_eq!(any, folder.join("wpn_a_any_0.wav"));
    assert_eq!(backend.calls.lock().unwrap()[0].format, "wav");
}

#[test]
fn ap_snd_21_a_variant_exported_once_is_reused_for_the_session() {
    let temp = tempfile::tempdir().unwrap();
    let backend = Arc::new(Writer::default());
    let preview = StockSoundPreview::new(backend.clone(), temp.path().join("s"));
    let cancel = CancelToken::new();
    let first = preview.export("a", Some("z"), 0, &cancel).unwrap();
    let second = preview.export("a", Some("z"), 0, &cancel).unwrap();
    assert_eq!(first, second);
    assert_eq!(backend.calls.lock().unwrap().len(), 1);
    std::fs::write(&first, vec![0u8; 44]).unwrap();
    preview.export("a", Some("z"), 0, &cancel).unwrap();
    assert_eq!(backend.calls.lock().unwrap().len(), 2, "a file of 44 bytes or less is only a header: exported again");
}

#[test]
fn ap_snd_21_a_wav_the_helper_wrote_elsewhere_is_moved_into_place() {
    let temp = tempfile::tempdir().unwrap();
    let elsewhere = temp.path().join("other.wav");
    let backend = Arc::new(Writer { write_elsewhere: Some(elsewhere.clone()), ..Writer::default() });
    let preview = StockSoundPreview::new(backend, temp.path().join("s"));
    let path = preview.export("a", Some("z"), 0, &CancelToken::new()).unwrap();
    assert!(path.is_file() && !elsewhere.exists());
}

#[test]
fn ap_snd_21_a_helper_that_wrote_nothing_says_so_and_errors_show_in_the_line() {
    let temp = tempfile::tempdir().unwrap();
    let silent = StockSoundPreview::new(Arc::new(Writer { skip_writing: true, ..Writer::default() }), temp.path().join("s"));
    assert_eq!(silent.export("a", None, 0, &CancelToken::new()).unwrap_err().to_string(), "The helper did not write the sound.");
    let failing = StockSoundPreview::new(Arc::new(Writer { fail_variant: Some(2), ..Writer::default() }), temp.path().join("s"));
    assert_eq!(failing.export("a", None, 2, &CancelToken::new()).unwrap_err().to_string(), "the zone could not be read");
}

#[test]
fn ap_snd_14_closing_the_preview_deletes_its_temp_folder() {
    let temp = tempfile::tempdir().unwrap();
    let folder = temp.path().join("apex-stock-sounds").join("1");
    let preview = StockSoundPreview::new(Arc::new(Writer::default()), folder.clone());
    preview.export("a", Some("z"), 0, &CancelToken::new()).unwrap();
    assert!(folder.is_dir());
    drop(preview);
    assert!(!folder.exists());
    assert_eq!(StockSoundPreview::MAX_SECONDS, 20);
}

// ── gdtdb /update ───────────────────────────────────────────────────────

fn install_with_gdtdb(script: &serde_json::Value) -> (FakeHelper, PathBuf) {
    let fake = FakeHelper::new(script);
    let root = fake.dir.path().join("bo3");
    let gdtdb = root.join("gdtdb");
    std::fs::create_dir_all(&gdtdb).unwrap();
    std::fs::copy(&fake.exe, gdtdb.join("gdtdb.exe")).unwrap();
    std::fs::write(gdtdb.join("fake.json"), std::fs::read(fake.dir.path().join("fake.json")).unwrap()).unwrap();
    (fake, root)
}

#[test]
fn ap_lib_11_gdtdb_update_without_gdtdb_says_to_run_it_before_linking() {
    let dir = tempfile::tempdir().unwrap();
    let missing = ap_stock::run_gdtdb_update(Some(dir.path()), std::time::Duration::from_secs(5));
    assert_eq!((missing.ok, missing.message.as_str()), (false, "gdtdb.exe isn't in the install, so run its update before linking."));
    assert_eq!(ap_stock::run_gdtdb_update(None, std::time::Duration::from_secs(5)), missing);
}

#[test]
fn ap_lib_11_gdtdb_update_that_exits_zero_is_ok_and_gets_the_update_switch() {
    let (fake, root) = install_with_gdtdb(&json!({}));
    let result = ap_stock::run_gdtdb_update(Some(&root), std::time::Duration::from_secs(20));
    assert_eq!((result.ok, result.message.as_str()), (true, ""));
    assert_eq!(std::fs::read_to_string(root.join("gdtdb").join("args.txt")).unwrap(), "/update");
    drop(fake);
}

#[test]
fn ap_lib_11_gdtdb_update_that_fails_reports_its_exit_code() {
    let (_fake, root) = install_with_gdtdb(&json!({ "exit_at_start": true }));
    let result = ap_stock::run_gdtdb_update(Some(&root), std::time::Duration::from_secs(20));
    assert_eq!((result.ok, result.message.as_str()), (false, "gdtdb stopped with code 1."));
}

#[test]
fn ap_lib_11_gdtdb_update_that_takes_too_long_is_killed() {
    let (_fake, root) = install_with_gdtdb(&json!({ "ignore_shutdown": true }));
    let started = std::time::Instant::now();
    let result = ap_stock::run_gdtdb_update(Some(&root), std::time::Duration::from_millis(500));
    assert_eq!((result.ok, result.message.as_str()), (false, "gdtdb took too long. Run its update before linking."));
    assert!(started.elapsed() < std::time::Duration::from_secs(10));
}

#[test]
fn ap_lib_11_a_gdtdb_that_can_not_start_says_why() {
    let dir = tempfile::tempdir().unwrap();
    let gdtdb = dir.path().join("gdtdb");
    std::fs::create_dir_all(&gdtdb).unwrap();
    std::fs::write(gdtdb.join("gdtdb.exe"), "not a program").unwrap();
    let result = ap_stock::run_gdtdb_update(Some(dir.path()), std::time::Duration::from_secs(5));
    assert!(!result.ok && !result.message.is_empty(), "{result:?}");
}
