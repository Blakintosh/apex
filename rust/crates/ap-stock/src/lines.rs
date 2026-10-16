//! Reading lines of a pipe with a ceiling on how long one may be. `BufRead::read_line` grows its buffer to whatever the
//! other side sends, so a helper that wrote a line without an end (or a 2 GB answer) could take the process's memory;
//! 0.4.4's `ReadLine` had that flaw (`ap_lib_fix_a_helper_line_has_a_ceiling`).

use std::io::{self, BufRead};

/// How much of an over-long line is kept from its start, to find which request it answered.
const HEAD: usize = 4096;
/// And from its end.
const TAIL: usize = 256;

/// One line of a pipe.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Line {
    /// The pipe ended with nothing more to read.
    End,
    /// A complete line, without its line ending.
    Text(Vec<u8>),
    /// A line longer than the ceiling. Its bytes were dropped; the start and end are kept for a look at its id.
    TooLong { head: Vec<u8>, tail: Vec<u8>, len: usize },
}

/// Reads the next line, keeping at most `max` bytes of it.
pub(crate) fn read_line(reader: &mut impl BufRead, max: usize) -> io::Result<Line> {
    let mut buf: Vec<u8> = Vec::new();
    let mut tail: Vec<u8> = Vec::new();
    let mut len = 0usize;
    let mut over = false;
    let mut any = false;
    loop {
        let chunk = match reader.fill_buf() {
            Ok(chunk) => chunk,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        if chunk.is_empty() {
            if !any {
                return Ok(Line::End);
            }
            break;
        }
        any = true;
        let (part, found) = match chunk.iter().position(|&b| b == b'\n') {
            Some(at) => (&chunk[..at], true),
            None => (chunk, false),
        };
        len += part.len();
        if over {
            tail.extend_from_slice(part);
            trim_front(&mut tail, TAIL);
        } else if buf.len() + part.len() > max {
            over = true;
            buf.extend_from_slice(part);
            tail = buf[buf.len().saturating_sub(TAIL)..].to_vec();
            buf.truncate(HEAD);
        } else {
            buf.extend_from_slice(part);
        }
        let used = part.len() + usize::from(found);
        reader.consume(used);
        if found {
            break;
        }
    }
    if over {
        return Ok(Line::TooLong { head: buf, tail, len });
    }
    if buf.last() == Some(&b'\r') {
        buf.pop();
    }
    Ok(Line::Text(buf))
}

fn trim_front(v: &mut Vec<u8>, keep: usize) {
    if v.len() > keep {
        v.drain(..v.len() - keep);
    }
}

/// The request id an over-long answer belongs to, found in the `"id":<n>` the start or the end of it shows.
pub(crate) fn sniff_id(head: &[u8], tail: &[u8]) -> Option<u64> {
    id_in(head).or_else(|| id_in(tail))
}

fn id_in(bytes: &[u8]) -> Option<u64> {
    const KEY: &[u8] = b"\"id\":";
    let at = bytes.windows(KEY.len()).position(|w| w == KEY)? + KEY.len();
    let digits: Vec<u8> = bytes[at..].iter().copied().skip_while(|b| *b == b' ').take_while(u8::is_ascii_digit).collect();
    std::str::from_utf8(&digits).ok()?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_split_and_the_last_may_lack_an_ending() {
        let mut r: &[u8] = b"one\r\ntwo\nthree";
        assert_eq!(read_line(&mut r, 100).unwrap(), Line::Text(b"one".to_vec()));
        assert_eq!(read_line(&mut r, 100).unwrap(), Line::Text(b"two".to_vec()));
        assert_eq!(read_line(&mut r, 100).unwrap(), Line::Text(b"three".to_vec()));
        assert_eq!(read_line(&mut r, 100).unwrap(), Line::End);
    }

    #[test]
    fn a_long_line_is_dropped_but_the_next_one_reads() {
        let mut text = br#"{"id":7,"result":""#.to_vec();
        text.extend(std::iter::repeat_n(b'x', 10_000));
        text.extend_from_slice(b"\"}\nnext\n");
        let mut r = io::BufReader::with_capacity(64, &text[..]);
        let Line::TooLong { head, tail, len } = read_line(&mut r, 1000).unwrap() else { unreachable!("the line is over the ceiling") };
        assert_eq!(len, 10_000 + 20);
        assert_eq!(sniff_id(&head, &tail), Some(7));
        assert!(tail.ends_with(b"\"}"));
        assert_eq!(read_line(&mut r, 1000).unwrap(), Line::Text(b"next".to_vec()));
    }

    #[test]
    fn an_id_at_the_end_is_found_too() {
        assert_eq!(sniff_id(b"{\"result\":[", b"],\"id\": 12}"), Some(12));
        assert_eq!(sniff_id(b"{}", b"{}"), None);
    }
}
