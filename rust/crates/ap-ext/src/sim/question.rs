//! The words of the "load this preview module?" question (C# `ModuleQuestion`, AP-EXT-18, AP-PREV-68): the plain
//! sentence, the extension and its version on a line of their own, the file's name, what changed since the user
//! answered for another build, and the full path and hash behind Details. Everything from the manifest or the disk is
//! made displayable, so nothing in it reads as Apex's own words.

use std::time::SystemTime;

use super::api::ConsentRequest;
use super::consent::civil_from_days;
use crate::loader::{MAX_VERSION_LENGTH, cut_utf16};
use crate::text::{displayable, trim};

pub const LEAD: &str = "It runs inside Apex with your permissions, so load it only if you trust where the extension came \
                        from. Editing and saving work either way.";

/// A wall-clock time: year, month, day, hour, minute.
pub type Civil = (i64, u32, u32, u32, u32);

/// A UTC time as a wall-clock time in UTC (tests; the app passes the user's local time zone).
pub fn utc_civil(t: SystemTime) -> Civil {
    let secs = t.duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let (y, m, d) = civil_from_days((secs / 86_400) as i64);
    let rem = secs % 86_400;
    (y, m, d, (rem / 3600) as u32, (rem % 3600 / 60) as u32)
}

const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

fn date((y, m, d, _, _): Civil) -> String {
    format!("{d} {} {y:04}", MONTHS[(m.clamp(1, 12) - 1) as usize])
}

fn date_time(c: Civil) -> String {
    format!("{} {:02}:{:02}", date(c), c.3, c.4)
}

/// The question as the preview shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Question {
    pub title: String,
    pub extension: String,
    pub version: Option<String>,
    pub file_name: String,
    /// For a module whose file differs from the one answered for: what differs.
    pub change: Option<String>,
    /// The full path and hash (behind Details).
    pub details: String,
}

impl Question {
    /// `local` turns a UTC time into the user's wall-clock time.
    pub fn of(request: &ConsentRequest, local: &dyn Fn(SystemTime) -> Civil) -> Question {
        let id = displayable(&request.extension_id, false);
        let version = cut_utf16(trim(&displayable(&request.extension_version, false)), MAX_VERSION_LENGTH);
        let file_name = request.module_path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        Question {
            title: if request.changed {
                format!("Load {id}'s changed preview module?")
            } else {
                format!("Load {id}'s preview module?")
            },
            extension: id,
            version: (!version.is_empty()).then_some(version),
            file_name: displayable(&file_name, false),
            change: request.changed.then(|| change_of(request, local)),
            details: format!(
                "{}\nSHA-256 {}",
                displayable(&request.module_path.to_string_lossy(), false),
                request.sha256
            ),
        }
    }

    /// The extension and its version on one line ("weapon-tech 0.4.0").
    pub fn extension_line(&self) -> String {
        match &self.version {
            Some(v) => format!("{} {v}", self.extension),
            None => self.extension.clone(),
        }
    }

    /// The question's body as the confirmation dialog shows it, line by line: the lead, the extension, the version and
    /// the file each on a line of their own (C# `ModuleQuestions` fallback).
    pub fn body(&self) -> String {
        let mut lines = vec![LEAD.to_owned(), String::new(), format!("Extension: {}", self.extension)];
        if let Some(v) = &self.version {
            lines.push(format!("Version: {v}"));
        }
        lines.push(format!("File: {}", self.file_name));
        if let Some(c) = &self.change {
            lines.push(c.clone());
        }
        lines.join("\n")
    }
}

fn kb(bytes: u64) -> String {
    if bytes < 1024 { format!("{bytes} bytes") } else { format!("{:.1} KB", bytes as f64 / 1024.0) }
}

fn hash8(sha: &str) -> &str {
    sha.get(..8).unwrap_or(sha)
}

/// "Changed since you answered on 1 Oct 2026: SHA-256 1a2b3c4d (was 9f8e7d6c), 412.5 KB (+3.2 KB), modified …".
pub fn change_of(r: &ConsentRequest, local: &dyn Fn(SystemTime) -> Civil) -> String {
    let mut parts = Vec::new();
    let Some(p) = &r.previous else {
        parts.push(format!("SHA-256 {}", hash8(&r.sha256)));
        if r.size > 0 {
            parts.push(kb(r.size));
        }
        if let Some(m) = r.modified {
            parts.push(format!("modified {}", date_time(local(m))));
        }
        return format!("The file changed while Apex was loading it: {}.", parts.join(", "));
    };
    parts.push(format!("SHA-256 {} (was {})", hash8(&r.sha256), hash8(&p.sha256)));
    if r.size > 0 {
        parts.push(match p.size {
            None => kb(r.size),
            Some(old) if old == r.size => format!("{} (same size)", kb(r.size)),
            Some(old) if r.size > old => format!("{} (+{})", kb(r.size), kb(r.size - old)),
            Some(old) => format!("{} (−{})", kb(r.size), kb(old - r.size)),
        });
    }
    if let Some(modified) = r.modified {
        parts.push(match p.modified {
            Some(was) => format!("modified {} (was {})", date_time(local(modified)), date_time(local(was))),
            None => format!("modified {}", date_time(local(modified))),
        });
    }
    format!("Changed since you answered on {}: {}.", date(local(p.answered)), parts.join(", "))
}
