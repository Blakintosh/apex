//! The port against the C# (`oracle/Program.cs` run over `tests/fixtures`, its output in `tests/golden`): manifests
//! with every diagnostic, visibleWhen, the record and parts codecs, key labels, export, the registry's merge, the
//! recoil driver and spray trace (float for float), and the module image check over the fixture DLLs and damaged
//! copies of them. Where the port fixes a C# bug the golden still says what 0.4.4 did, and the test says so.
//!
//! To record again: build Apex (Debug), then `dotnet run --project rust/crates/ap-ext/oracle -- rust/crates/ap-ext/tests/fixtures rust/crates/ap-ext/tests/golden`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "a test fails by panicking")]

mod common;

use common::*;

fn same(name: &str, got: &str) {
    let d = diff(&golden(name), got);
    assert!(d.is_empty(), "{name} differs from the C#:\n{}", d.join("\n"));
}

#[test]
fn ap_ext_02_manifests_and_every_diagnostic_match_the_csharp() {
    let golden_lines = golden("manifests.txt");
    let mut groups = groups();
    // Fixed from 0.4.4: a manifest with a UTF-8 byte order mark loads (0.4.4 left it out as invalid JSON). The golden
    // says what 0.4.4 did, so the comparison sets the BOM manifest aside on both sides (the fix has its own test).
    let edges = groups.get_mut("edges").unwrap();
    let before = edges.manifests.len();
    edges.manifests.retain(|m| m.id != "bom");
    assert_eq!(edges.manifests.len(), before - 1, "the port loads the manifest with a byte order mark");
    assert!(!edges.diagnostics.iter().any(|d| d.extension == "bom"));
    // Fixed from 0.4.4: a rule reading the switch Apex adds isn't noted as reading no field.
    let switch_note = "reads rdOn, which isn't one of its fields";
    let want: Vec<&str> =
        golden_lines.lines().filter(|l| !l.starts_with("!\tDisabled\tbom\t") && !l.contains(switch_note)).collect();
    let d = diff(&want.join("\n"), manifests_dump(&groups).trim_end());
    assert!(d.is_empty(), "manifests differ from the C#:\n{}", d.join("\n"));
}

#[test]
fn ap_ext_06_visible_when_matches_the_csharp() {
    same("rules.txt", &rules_dump());
}

#[test]
fn ap_ext_13_record_codec_matches_the_csharp() {
    let groups = groups();
    same("records.txt", &records_dump(&codec_manifests(&groups)));
}

#[test]
fn ap_ext_13_parts_codec_matches_the_csharp() {
    let groups = groups();
    same("parts.txt", &parts_dump(&codec_manifests(&groups)));
}

#[test]
fn ap_prev_68_key_labels_match_the_csharp() {
    let groups = groups();
    same("notes.txt", &notes_dump(&groups["notes"].manifests[0], &groups["main"].manifests[0]));
}

#[test]
fn ap_ext_16_export_matches_the_csharp() {
    let groups = groups();
    same("export.txt", &export_dump(&codec_manifests(&groups)));
}

#[test]
fn ap_ext_04_registry_merge_matches_the_csharp() {
    same("registry.txt", &registry_dump());
}

#[test]
fn ap_prev_62_64_driver_and_spray_trace_match_the_csharp_float_for_float() {
    same("recoil.txt", &recoil_dump());
}

#[test]
fn ap_ext_18_module_images_match_the_csharp() {
    same("image.txt", &image_dump());
}
