//! Decoded sounds by file path (C# `DecodedSoundCache`, AP-SND-09): case-insensitive, least recently used first out,
//! bounded by bytes and by entries. A file that would not decode is remembered as `None` and still costs an entry, so
//! a corpus of bad files can't grow it without limit. Not thread-safe: the audio worker is its only user.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

/// What an entry costs beyond its samples (also the whole cost of a remembered failure).
pub const ENTRY_OVERHEAD_BYTES: u64 = 4096;

/// A decoded sound: interleaved stereo at the mixer's rate.
pub type Samples = Arc<[f32]>;

/// The cache.
#[derive(Debug)]
pub struct DecodedSoundCache {
    budget_bytes: u64,
    max_entries: usize,
    entries: HashMap<String, (Option<Samples>, u64)>,
    order: BTreeMap<u64, String>,
    tick: u64,
    bytes: u64,
}

fn key(path: &str) -> String {
    path.to_lowercase()
}

fn cost(samples: Option<&Samples>) -> u64 {
    ENTRY_OVERHEAD_BYTES + samples.map_or(0, |s| s.len() as u64 * 4)
}

impl DecodedSoundCache {
    /// A cache within `budget_bytes` and `max_entries`.
    #[must_use]
    pub fn new(budget_bytes: u64, max_entries: usize) -> Self {
        Self { budget_bytes, max_entries, entries: HashMap::new(), order: BTreeMap::new(), tick: 0, bytes: 0 }
    }

    /// Bytes held (samples plus per-entry overhead).
    #[must_use]
    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    /// Entries held.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// No entries.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// `Some(samples)` when `path` is cached (the samples, or `None` inside for a file that won't decode); marks it
    /// recently used.
    pub fn get(&mut self, path: &str) -> Option<Option<Samples>> {
        let k = key(path);
        self.tick += 1;
        let tick = self.tick;
        let (samples, old_tick) = self.entries.get_mut(&k)?;
        let old = std::mem::replace(old_tick, tick);
        let out = samples.clone();
        self.order.remove(&old);
        self.order.insert(tick, k);
        Some(out)
    }

    /// Caches `samples` for `path` (replacing any entry), then evicts the oldest past the bounds.
    pub fn add(&mut self, path: &str, samples: Option<Samples>) {
        let k = key(path);
        if let Some((old, tick)) = self.entries.remove(&k) {
            self.order.remove(&tick);
            self.bytes -= cost(old.as_ref());
        }
        self.tick += 1;
        let mine = self.tick;
        self.bytes += cost(samples.as_ref());
        self.entries.insert(k.clone(), (samples, mine));
        self.order.insert(mine, k);
        while self.bytes > self.budget_bytes || self.entries.len() > self.max_entries {
            let Some((&oldest, _)) = self.order.iter().next() else { break };
            if oldest == mine {
                break;
            }
            if let Some(gone_key) = self.order.remove(&oldest)
                && let Some((gone, _)) = self.entries.remove(&gone_key)
            {
                self.bytes -= cost(gone.as_ref());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sound(n: usize) -> Option<Samples> {
        Some(vec![0.0_f32; n].into())
    }

    #[test]
    fn ap_snd_09_paths_are_case_insensitive() {
        let mut c = DecodedSoundCache::new(1 << 20, 10);
        c.add(r"C:\Sounds\A.wav", sound(4));
        assert!(c.get(r"c:\sounds\a.WAV").is_some());
        assert_eq!(c.len(), 1);
    }

    #[test]
    fn ap_snd_09_least_recently_used_goes_first_within_the_entry_bound() {
        let mut c = DecodedSoundCache::new(1 << 20, 2);
        c.add("a", sound(1));
        c.add("b", sound(1));
        assert!(c.get("a").is_some()); // a is now newer than b
        c.add("c", sound(1));
        assert!(c.get("b").is_none());
        assert!(c.get("a").is_some() && c.get("c").is_some());
    }

    #[test]
    fn ap_snd_09_the_byte_budget_evicts_but_never_the_entry_just_added() {
        let one = ENTRY_OVERHEAD_BYTES + 4 * 1000;
        let mut c = DecodedSoundCache::new(one * 2, 100);
        c.add("a", sound(1000));
        c.add("b", sound(1000));
        c.add("c", sound(1000));
        assert!(c.get("a").is_none());
        assert_eq!(c.bytes(), one * 2);
        let mut tiny = DecodedSoundCache::new(10, 100);
        tiny.add("big", sound(1000));
        assert_eq!(tiny.len(), 1);
    }

    #[test]
    fn ap_snd_09_a_failed_decode_is_cached_as_none_at_4_kb() {
        let mut c = DecodedSoundCache::new(1 << 20, 10);
        c.add("bad", None);
        assert_eq!(c.get("bad"), Some(None));
        assert_eq!(c.bytes(), ENTRY_OVERHEAD_BYTES);
        c.add("bad", sound(10));
        assert_eq!(c.bytes(), ENTRY_OVERHEAD_BYTES + 40);
    }

    #[test]
    fn ap_snd_09_bad_files_cannot_grow_it_without_limit() {
        let mut c = DecodedSoundCache::new(u64::MAX, 512);
        for i in 0..2000 {
            c.add(&format!("bad{i}"), None);
        }
        assert_eq!(c.len(), 512);
    }
}
