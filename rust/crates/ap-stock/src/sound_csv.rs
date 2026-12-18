//! Reading a soundalias CSV: the header and the rows (quoted cells may hold commas, quotes and line breaks). Comment
//! rows (starting with #) are skipped. (C# `StockSoundCopier.ReadCsv`.)

/// A file's text: UTF-8, a byte-order mark dropped, bad bytes replaced.
pub fn text_of(bytes: &[u8]) -> String {
    let body = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    String::from_utf8_lossy(body).into_owned()
}

/// The header and the rows of a CSV.
pub fn read_csv(text: &str) -> (Vec<String>, Vec<Vec<String>>) {
    let chars: Vec<char> = text.chars().collect();
    let mut records: Vec<Vec<String>> = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut cell = String::new();
    let mut quoted = false;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if quoted {
            if c == '"' && chars.get(i + 1) == Some(&'"') {
                cell.push('"');
                i += 1;
            } else if c == '"' {
                quoted = false;
            } else {
                cell.push(c);
            }
        } else if c == '"' && cell.is_empty() {
            quoted = true;
        } else if c == ',' {
            row.push(std::mem::take(&mut cell));
        } else if c == '\r' || c == '\n' {
            if c == '\r' && chars.get(i + 1) == Some(&'\n') {
                i += 1;
            }
            row.push(std::mem::take(&mut cell));
            if row.len() > 1 || !row[0].is_empty() {
                records.push(std::mem::take(&mut row));
            } else {
                row.clear();
            }
        } else {
            cell.push(c);
        }
        i += 1;
    }
    if !cell.is_empty() || !row.is_empty() {
        row.push(cell);
        records.push(row);
    }
    if records.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let header = records.remove(0);
    let rows = records.into_iter().filter(|r| !r.first().is_some_and(|c| c.starts_with('#'))).collect();
    (header, rows)
}
