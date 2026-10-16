//! A module's or extension's sentence in the words of the form (C# `ExtensionKeyText`, AP-PREV-68): each key token in
//! it (`wtFireTimeMs`, a list key `wtKick#` or `wtKick3`, a stem `wtKick*`) is replaced by the label the form shows for
//! the field or table that owns it, in quotes; anything else is left as written. Generic: Apex knows no extension's
//! keys.
//!
//! - a field's key: that field's label;
//! - a list's key, pattern or numbered key: the table's label ("Kick sets", "Kick sets row 3");
//! - a stem `X*`: the table whose stem is X, else the field whose key is X, else, when every key starting with X is in
//!   one section, the words their labels share ("Spring: gun, hip" and "Spring: gun, ADS": "Spring: gun"), else that
//!   section's title. A stem matching keys in several sections, or none, is left as written.

use std::borrow::Cow;

use ap_gdf::ci::{eq_ignore_case, lower_char};

use crate::manifest::Manifest;
use crate::records::strip_prefix_ci;

/// `text` with the manifest's key tokens replaced by labels (borrowed as it is when there were none).
pub fn to_labels<'t>(text: &'t str, manifest: &Manifest) -> Cow<'t, str> {
    let b = text.as_bytes();
    let mut out: Option<String> = None;
    let mut at = 0;
    let mut i = 0;
    while i < b.len() {
        if !(b[i].is_ascii_alphabetic() || b[i] == b'_') {
            i += 1;
            continue;
        }
        let start = i;
        i += 1;
        while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
            i += 1;
        }
        if i < b.len() && (b[i] == b'#' || b[i] == b'*') {
            i += 1;
        }
        let token = &text[start..i];
        let Some(label) = label_of(token, manifest) else { continue };
        let s = out.get_or_insert_with(|| String::with_capacity(text.len()));
        // Quoted, as the app names a label elsewhere: a label's own colons and commas then read as its own.
        s.push_str(&text[at..start]);
        s.push('“');
        s.push_str(&label);
        s.push('”');
        at = i;
    }
    match out {
        None => Cow::Borrowed(text),
        Some(mut s) => {
            s.push_str(&text[at..]);
            Cow::Owned(s)
        }
    }
}

/// The label for one token, or `None` when it names nothing in the manifest.
pub fn label_of(token: &str, manifest: &Manifest) -> Option<String> {
    if let Some(stem) = token.strip_suffix('*') {
        if stem.is_empty() {
            return None;
        }
        if let Some(l) = manifest.records().find(|l| eq_ignore_case(&l.base, stem)) {
            return Some(l.def.label.clone());
        }
        if let Some(f) = manifest.fields().find(|f| eq_ignore_case(&f.def.key, stem)) {
            return Some(f.def.label.clone());
        }
        let mut owners: Vec<(usize, &str)> = Vec::new();
        for (s, section) in manifest.sections.iter().enumerate() {
            for f in &section.fields {
                if strip_prefix_ci(&f.def.key, stem).is_some() {
                    owners.push((s, &f.def.label));
                }
            }
        }
        for (s, section) in manifest.sections.iter().enumerate() {
            for l in &section.records {
                if strip_prefix_ci(&l.base, stem).is_some() {
                    owners.push((s, &l.def.label));
                }
            }
        }
        let first = owners.first()?.0;
        if owners.iter().any(|o| o.0 != first) {
            return None;
        }
        if owners.len() == 1 {
            return Some(owners[0].1.to_owned());
        }
        let labels: Vec<&str> = owners.iter().map(|o| o.1).collect();
        return Some(shared_words(&labels).unwrap_or_else(|| manifest.sections[first].title.clone()));
    }
    if let Some(f) = manifest.fields().find(|f| eq_ignore_case(&f.def.key, token)) {
        return Some(f.def.label.clone());
    }
    for l in manifest.records() {
        if eq_ignore_case(&l.def.key, token) {
            return Some(l.def.label.clone());
        }
        if let Some(n) = l.number_of(token) {
            return Some(format!("{} row {n}", l.def.label));
        }
    }
    None
}

/// The whole words every label starts with, without trailing punctuation; `None` when they share none.
fn shared_words(labels: &[&str]) -> Option<String> {
    let chars: Vec<Vec<char>> = labels.iter().map(|l| l.chars().collect()).collect();
    let first = &chars[0];
    let mut length = first.len();
    for l in &chars[1..] {
        let mut n = 0;
        while n < length && n < l.len() && lower_char(l[n]) == lower_char(first[n]) {
            n += 1;
        }
        length = n;
    }
    // Back to a word's end: "Curve 0: hold" and "Curve 1: kick" share "Curve ", not "Curve 0".
    if chars.iter().any(|l| l.len() > length && l[length].is_alphanumeric())
        && length > 0
        && first[length - 1].is_alphanumeric()
    {
        while length > 0 && first[length - 1].is_alphanumeric() {
            length -= 1;
        }
    }
    let shared: String = first[..length].iter().collect();
    let shared = shared.trim_end_matches([' ', ',', ':', ';', '-', '(', '/']);
    (!shared.is_empty()).then(|| shared.to_owned())
}
