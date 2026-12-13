//! The leak scan (from `release.ps1`'s `Test-LeakedPaths`): a shipped file must not hold the repo folder, the user
//! profile, `C:\Users\` or `I:\SteamLibrary`, as ASCII or UTF-16, in any case.

use std::path::Path;

/// One forbidden string found in a file.
#[derive(Debug, PartialEq, Eq)]
pub struct Leak {
    pub needle: String,
    pub wide: bool,
    /// Some printable characters around the first hit, to find where it comes from.
    pub context: String,
}

/// The strings a release must not hold: each path in its backslash, doubled-backslash and slash forms.
pub fn forbidden(repo: &Path, user_profile: Option<&str>, cargo_home: Option<&str>) -> Vec<String> {
    let mut paths: Vec<String> = vec![repo.to_string_lossy().into_owned()];
    if let Some(parent) = repo.parent().filter(|p| p.components().any(|c| matches!(c, std::path::Component::Normal(_)))) {
        paths.push(parent.to_string_lossy().into_owned());
    }
    paths.extend(user_profile.map(str::to_owned));
    paths.extend(cargo_home.map(str::to_owned));
    let mut out = Vec::new();
    for path in paths.iter().map(|p| p.trim_end_matches(['\\', '/']).to_owned()).filter(|p| !p.is_empty()) {
        let back = path.replace('/', "\\");
        out.push(back.replace('\\', "\\\\"));
        out.push(back.replace('\\', "/"));
        out.push(back);
    }
    out.push("C:\\Users\\".into());
    out.push("I:\\SteamLibrary".into());
    out.sort();
    out.dedup();
    out
}

/// Every needle that `bytes` holds, ASCII or UTF-16LE, ignoring ASCII case. One hit per needle and encoding.
pub fn scan(bytes: &[u8], needles: &[String]) -> Vec<Leak> {
    let mut lower = bytes.to_vec();
    lower.make_ascii_lowercase();
    let mut leaks = Vec::new();
    for needle in needles {
        let ascii: Vec<u8> = needle.to_ascii_lowercase().into_bytes();
        let wide: Vec<u8> = needle.to_ascii_lowercase().encode_utf16().flat_map(u16::to_le_bytes).collect();
        for (pattern, is_wide) in [(ascii, false), (wide, true)] {
            if let Some(at) = memchr::memmem::find(&lower, &pattern) {
                leaks.push(Leak { needle: needle.clone(), wide: is_wide, context: context(bytes, at, pattern.len(), is_wide) });
            }
        }
    }
    leaks
}

fn context(bytes: &[u8], at: usize, len: usize, wide: bool) -> String {
    let margin = if wide { 60 } else { 30 };
    let from = at.saturating_sub(margin);
    let to = (at + len + margin).min(bytes.len());
    let chunk = &bytes[from..to];
    let text: String = if wide {
        let units: Vec<u16> = chunk.chunks_exact(2).map(|p| u16::from_le_bytes([p[0], p[1]])).collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(chunk).into_owned()
    };
    text.chars().map(|c| if c.is_control() { '.' } else { c }).collect()
}

/// Scans a file on disk.
pub fn scan_file(path: &Path, needles: &[String]) -> anyhow::Result<Vec<Leak>> {
    let bytes = std::fs::read(path)?;
    Ok(scan(&bytes, needles))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn needles() -> Vec<String> {
        forbidden(Path::new("J:\\Github\\apex-public"), Some("C:\\Users\\someone"), None)
    }

    #[test]
    fn ap_shots_76_a_clean_file_has_no_leaks() {
        assert!(scan(b"MZ nothing here but /_/crates/apex/src/main.rs", &needles()).is_empty());
    }

    #[test]
    fn ap_shots_76_ascii_hits_ignore_case_and_name_the_needle() {
        let leaks = scan(b"xx j:\\github\\APEX-PUBLIC\\rust\\x.rs xx", &needles());
        assert!(leaks.iter().any(|l| l.needle == "J:\\Github\\apex-public" && !l.wide && l.context.contains("rust")));
        let sibling = scan(b"xx j:\\github\\titanium-kit\\crates\\titanium\\src\\lib.rs xx", &needles());
        assert!(sibling.iter().any(|l| l.needle == "J:\\Github" && !l.wide && l.context.contains("titanium-kit")));
    }

    #[test]
    fn ap_shots_76_utf16_hits_are_found() {
        let wide: Vec<u8> = "I:\\SteamLibrary\\steamapps".encode_utf16().flat_map(u16::to_le_bytes).collect();
        let leaks = scan(&wide, &needles());
        assert_eq!(leaks.len(), 1);
        assert!(leaks[0].wide);
        assert_eq!(leaks[0].needle, "I:\\SteamLibrary");
    }

    #[test]
    fn ap_shots_76_the_profile_and_users_folder_are_forbidden_in_every_slash_form() {
        let list = needles();
        for want in ["C:\\Users\\someone", "C:\\\\Users\\\\someone", "C:/Users/someone", "C:\\Users\\", "I:\\SteamLibrary", "J:/Github/apex-public"] {
            assert!(list.iter().any(|n| n == want), "{want} is not forbidden");
        }
        assert_eq!(scan(b"C:/Users/someone/.cargo", &list).len(), 1);
    }
}
