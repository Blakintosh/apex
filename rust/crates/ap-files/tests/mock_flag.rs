//! AP-BOOT-07: `--mock` counts as `APEX_FORCE_MOCK=1` for everything that reads the environment, so a sample-data run
//! reads and writes no `ui.json`, no session journal, and finds no install. Its own test binary: the flag is
//! process-wide.

use ap_files::DetectInputs;
use ap_files::session::SessionEnv;
use ap_files::settings::{DataEnv, args_ask_for_mock, mock_forced, request_mock};

#[test]
fn ap_boot_07_mock_on_the_command_line_keeps_no_files() {
    assert!(args_ask_for_mock(["--MOCK"]));
    assert!(args_ask_for_mock(["x", "--mock"]));
    assert!(!args_ask_for_mock(["--mocks", "mock"]));
    let before = std::env::var("APEX_FORCE_MOCK").is_ok_and(|v| v == "1");
    assert_eq!(mock_forced(), before);
    request_mock();
    assert!(mock_forced());

    // With no override naming a folder, no settings folder, no session folder, no install.
    let data = DataEnv { data_dir: None, settings_dir: None, ..DataEnv::from_system() };
    assert!(data.force_mock);
    assert_eq!(data.folders(), None, "ui.json is neither read nor written");
    let session = SessionEnv { session_dir: None, ..SessionEnv::from_system() };
    assert!(session.force_mock);
    assert_eq!(session.root(), None, "no session journal");
    assert!(DetectInputs::from_system().force_mock);
}
