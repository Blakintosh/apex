//! A read-only look at a real install, only when `APEX_TEST_BO3` names it: the soundalias CSVs are indexed and a few
//! aliases resolve to raw files that decode. Nothing is written, and no sound device is opened.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::PathBuf;

use ap_audio::decode::decode_file;
use ap_audio::{SoundAliasIndex, SoundState};

#[test]
fn the_installs_soundalias_csvs_index_and_a_few_raw_sounds_decode() {
    let Some(root) = std::env::var_os("APEX_TEST_BO3").map(PathBuf::from) else { return };
    let index = SoundAliasIndex::for_install(&root);
    index.ready();
    let stats = index.stats();
    assert!(stats.names > 0, "no aliases indexed under {}", root.display());
    let templates = root.join("share").join("raw").join("sound").join("templates");
    if std::fs::read_dir(&templates).is_ok_and(|d| d.flatten().any(|e| e.path().extension().is_some_and(|x| x == "csv"))) {
        assert!(stats.templates > 0, "the install's sound templates were not read");
    }

    // Walk the raw folder for a handful of wavs the index can name; resolving the alias that uses one proves the path
    // rules, decoding it proves the decoder. Aliases are found by scanning the CSVs for a name with a raw file.
    let csvs = root.join("share").join("raw").join("sound").join("aliases");
    let mut decoded = 0;
    'files: for entry in std::fs::read_dir(&csvs).into_iter().flatten().flatten() {
        let Ok(text) = std::fs::read_to_string(entry.path()) else { continue };
        for line in text.lines().skip(1).take(4000) {
            let name = line.split(',').next().unwrap_or("").trim();
            if name.is_empty() || name.starts_with('#') {
                continue;
            }
            let r = index.resolve(name);
            if r.state == SoundState::Playable {
                if let Some(v) = r.variants.first()
                    && decode_file(&v.path).is_ok()
                {
                    decoded += 1;
                }
                if decoded >= 3 {
                    break 'files;
                }
            }
        }
    }
    // Not every install has raw sounds (stock sounds ship in the banks); when it does, a few must decode.
    let with_raw = std::fs::read_dir(root.join("sound_assets")).is_ok_and(|mut d| d.next().is_some());
    if with_raw {
        assert!(decoded > 0, "none of the first aliases with raw files decoded");
    }
}
