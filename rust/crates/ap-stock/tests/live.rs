//! A look at a real install's `stock.db`, when there is one. Returns at once unless `APEX_TEST_BO3` names the install
//! (for example `I:\SteamLibrary\steamapps\common\Call of Duty Black Ops III`). It only **reads**: it opens the index
//! read-only and never starts the helper, so nothing under `%LOCALAPPDATA%\BO3ModTools` or the install changes.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::PathBuf;

use ap_stock::{CancelToken, StockDb, StockEnv, StockQuery, canonical};

#[test]
fn ap_lib_02_live_the_real_index_reads_when_it_exists() {
    let Some(root) = std::env::var_os("APEX_TEST_BO3").map(PathBuf::from) else {
        return;
    };
    let env = StockEnv::from_system();
    let Some(path) = env.default_db_path(&canonical(&root)) else {
        return;
    };
    if !path.is_file() {
        return;
    }
    let db = StockDb::new(path);
    assert_eq!(db.schema_problem(), None, "the real index has the schema this Apex reads");
    let meta = db.meta().unwrap();
    assert!(meta.assets > 0 && meta.zones > 0, "{meta:?}");
    assert!(db.asset_count().unwrap() > 0);
    let result = db.search(&StockQuery::new(vec!["ar_standard".to_owned()], vec!["weapon".to_owned()]), &CancelToken::new()).unwrap();
    assert!(result.total > 0 && !result.items.is_empty());
    assert!(result.items.iter().all(|hit| hit.kind() == "weapon" && !hit.zones.is_empty()));
}
