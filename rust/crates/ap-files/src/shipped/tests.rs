//! Row AP-DATA-41: what the game ships. Everything runs in temp folders; nothing here touches an install.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "tests")]

use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;

fn install(lists: &[(&str, &str)]) -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("zone_source").join("all").join("assetlist");
    fs::create_dir_all(&dir).unwrap();
    for (name, text) in lists {
        fs::write(dir.join(name), text).unwrap();
    }
    root
}

/// An index that ships what it is told to, and counts how often it is asked.
struct Index {
    ships: Vec<(&'static str, &'static str)>,
    asked: AtomicUsize,
}

impl ShipsIndex for Index {
    fn ships(&self, asset_type: &str, name: &str) -> bool {
        self.asked.fetch_add(1, Ordering::SeqCst);
        self.ships.iter().any(|&(t, n)| t == asset_type && n == name)
    }
}

fn index(ships: &[(&'static str, &'static str)]) -> Arc<Index> {
    Arc::new(Index { ships: ships.to_vec(), asked: AtomicUsize::new(0) })
}

#[test]
fn ap_data_41_a_list_line_is_type_comma_name_and_ignores_case_and_padding() {
    let root = install(&[("all.csv", "image,$white\r\n  Image , $Black \nxmodel,a,b\nno comma here\n,leading\n\n")]);
    let set = ShippedSet::from_lists(root.path());
    assert!(set.contains("image", "$white"));
    assert!(set.contains("IMAGE", "$WHITE"));
    assert!(set.contains("image", "$black"), "both parts trimmed");
    assert!(set.contains("xmodel", "a,b"), "the name is everything after the first comma");
    assert!(!set.contains("xmodel", "a"));
    assert_eq!(set.len(), 3, "a line with no comma, or starting with one, names nothing");
}

#[test]
fn ap_data_41_a_shipped_material_is_named_without_its_techset_folder() {
    let root = install(&[(
        "m.csv",
        "material,mc/global_invisible\r\nMATERIAL,wpn/deep/x\nmaterial,plain\nmaterial,/rooted\nimage,mc/keepme\n",
    )]);
    let set = ShippedSet::from_lists(root.path());
    assert!(set.contains("material", "global_invisible"));
    assert!(!set.contains("material", "mc/global_invisible"));
    assert!(set.contains("material", "deep/x"), "only the first folder goes");
    assert!(set.contains("material", "plain"));
    assert!(set.contains("material", "/rooted"), "a slash at the start is not a folder");
    assert!(set.contains("image", "mc/keepme"), "only materials lose it");
}

#[test]
fn ap_data_41_every_csv_in_the_folder_counts_and_other_files_do_not() {
    let root = install(&[
        ("a.csv", "image,one\n"),
        ("B.CSV", "image,two\n"),
        ("c.txt", "image,three\n"),
        ("d.csv.bak", "image,four\n"),
    ]);
    let set = ShippedSet::from_lists(root.path());
    assert!(set.contains("image", "one") && set.contains("image", "two"));
    assert!(!set.contains("image", "three") && !set.contains("image", "four"));
}

#[test]
fn ap_data_41_lines_end_at_cr_lf_or_crlf_and_a_byte_order_mark_is_skipped() {
    let root = install(&[("a.csv", "\u{feff}image,one\rimage,two\nimage,three\r\nimage,four")]);
    let set = ShippedSet::from_lists(root.path());
    assert_eq!(set.len(), 4);
    assert!(set.contains("image", "one"), "the mark is not part of the first type");
    assert!(set.contains("image", "four"), "no final newline needed");
}

#[test]
fn ap_data_41_no_lists_means_nothing_ships() {
    assert!(ShippedSet::from_lists(tempfile::tempdir().unwrap().path()).is_empty());
    assert!(ShippedSet::from_lists(Path::new(r"X:\no\such\install")).is_empty());
}

#[test]
fn ap_data_41_the_first_ask_waits_for_the_lists() {
    let root = install(&[("a.csv", "image,$white\n")]);
    let shipped = ShippedAssets::new();
    shipped.use_install(Some(root.path()), None);
    assert!(shipped.contains("image", "$white"), "asked straight after use_install, answered once read");
    assert!(!shipped.contains("image", "$other"));
    assert!(!shipped.contains("image", ""), "no name ships nothing");
}

#[test]
fn ap_data_41_with_no_install_nothing_ships() {
    let shipped = ShippedAssets::new();
    assert!(!shipped.contains("image", "$white"), "before any install");
    shipped.use_install(None, None);
    assert!(!shipped.contains("image", "$white"));
}

#[test]
fn ap_data_41_the_stock_index_answers_when_there_is_one_and_the_lists_are_not_read() {
    let root = install(&[("a.csv", "image,from_list\n")]);
    let db = index(&[("image", "from_index")]);
    let shipped = ShippedAssets::new();
    shipped.use_install(Some(root.path()), Some(db.clone()));
    assert!(shipped.contains("image", "from_index"));
    assert!(!shipped.contains("image", "from_list"), "the index is the whole answer");
    assert_eq!(db.asked.load(Ordering::SeqCst), 2);
}

#[test]
fn ap_data_41_an_index_that_goes_away_hands_the_answer_back_to_the_lists() {
    let root = install(&[("a.csv", "image,from_list\n")]);
    let shipped = ShippedAssets::new();
    shipped.use_install(Some(root.path()), Some(index(&[("image", "from_index")])));
    shipped.use_database(None);
    assert!(shipped.contains("image", "from_list"));
    assert!(!shipped.contains("image", "from_index"));
    // And an index that turns up later takes over from the lists.
    shipped.use_database(Some(index(&[("image", "from_index")])));
    assert!(shipped.contains("image", "from_index"));
    assert!(!shipped.contains("image", "from_list"));
}

#[test]
fn ap_data_41_asking_for_the_same_install_again_does_not_read_it_again() {
    let root = install(&[("a.csv", "image,old\n")]);
    let shipped = ShippedAssets::new();
    shipped.use_install(Some(root.path()), None);
    assert!(shipped.contains("image", "old"));
    fs::write(root.path().join("zone_source/all/assetlist/a.csv"), "image,new\n").unwrap();
    shipped.use_install(Some(root.path()), None);
    assert!(shipped.contains("image", "old") && !shipped.contains("image", "new"));
    let upper = root.path().to_string_lossy().to_uppercase();
    shipped.use_install(Some(Path::new(&upper)), None);
    assert!(shipped.contains("image", "old"), "the same folder in other case is the same install");
    // Another install is read afresh.
    let other = install(&[("a.csv", "image,other\n")]);
    shipped.use_install(Some(other.path()), None);
    assert!(shipped.contains("image", "other") && !shipped.contains("image", "old"));
    shipped.use_install(None, None);
    assert!(!shipped.contains("image", "other"));
}

#[cfg(windows)]
#[test]
fn ap_data_fix_a_list_that_cannot_be_read_does_not_hide_the_others() {
    use std::os::windows::fs::OpenOptionsExt;
    let root = install(&[("a.csv", "image,first\n"), ("b.csv", "image,locked\n"), ("c.csv", "image,third\n")]);
    // Another program holds b.csv with no sharing. 0.4.4 stopped reading at the first list it couldn't open.
    let held = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(root.path().join("zone_source/all/assetlist/b.csv"))
        .unwrap();
    let set = ShippedSet::from_lists(root.path());
    drop(held);
    assert!(set.contains("image", "first"));
    assert!(set.contains("image", "third"), "a list after the locked one still counts");
    assert!(!set.contains("image", "locked"));
}
