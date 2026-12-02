//! a bounded LRU of an open pack's decompressed chunks. only chunks whose hash
//! was checked go in, and they are never read from disk again while cached

use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
};

/// chunk index to raw bytes, evicting the least recently used chunk once the
/// cached bytes would pass `cap`
pub struct ChunkCache {
    cap: u64,
    bytes: u64,
    /// chunk index to its bytes and when it was last used
    chunks: HashMap<usize, (Arc<Vec<u8>>, u64)>,
    /// last use to chunk index, oldest first
    by_use: BTreeMap<u64, usize>,
    clock: u64,
}

impl ChunkCache {
    pub(crate) fn new(cap: u64) -> Self {
        Self {
            cap,
            bytes: 0,
            chunks: HashMap::new(),
            by_use: BTreeMap::new(),
            clock: 0,
        }
    }

    const fn tick(&mut self) -> u64 {
        self.clock = self.clock.wrapping_add(1);
        self.clock
    }

    /// the cached bytes of `chunk`, marking it as just used
    pub(crate) fn get(&mut self, chunk: usize) -> Option<Arc<Vec<u8>>> {
        let now = self.tick();
        let (bytes, used) = self.chunks.get_mut(&chunk)?;
        self.by_use.remove(used);
        *used = now;
        self.by_use.insert(now, chunk);
        Some(Arc::clone(bytes))
    }

    /// caches `bytes` as `chunk`, which the caller has verified. a chunk
    /// bigger than the cap is never cached
    pub(crate) fn insert(&mut self, chunk: usize, bytes: Arc<Vec<u8>>) {
        let len = bytes.len() as u64;
        if len > self.cap || self.chunks.contains_key(&chunk) {
            return;
        }
        while self.bytes + len > self.cap {
            let Some((_, oldest)) = self.by_use.pop_first() else {
                break;
            };
            if let Some((evicted, _)) = self.chunks.remove(&oldest) {
                self.bytes -= evicted.len() as u64;
            }
        }
        let now = self.tick();
        self.chunks.insert(chunk, (bytes, now));
        self.by_use.insert(now, chunk);
        self.bytes += len;
    }

    /// bytes cached now
    pub(crate) const fn bytes(&self) -> u64 {
        self.bytes
    }

    #[cfg(test)]
    pub(crate) fn contains(&self, chunk: usize) -> bool {
        self.chunks.contains_key(&chunk)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(len: usize) -> Arc<Vec<u8>> {
        Arc::new(vec![0u8; len])
    }

    #[test]
    fn evicts_the_least_recently_used() {
        let mut cache = ChunkCache::new(30);
        cache.insert(0, chunk(10));
        cache.insert(1, chunk(10));
        cache.insert(2, chunk(10));
        assert!(cache.get(0).is_some());
        // 1 is now the oldest
        cache.insert(3, chunk(10));
        assert!(!cache.contains(1));
        assert!(cache.contains(0) && cache.contains(2) && cache.contains(3));
        assert_eq!(cache.bytes(), 30);
    }

    #[test]
    fn never_passes_the_cap() {
        let mut cache = ChunkCache::new(25);
        for i in 0..100 {
            cache.insert(i, chunk(1 + i % 12));
            assert!(cache.bytes() <= 25, "{}", cache.bytes());
        }
    }

    #[test]
    fn chunk_bigger_than_the_cap_is_never_cached() {
        let mut cache = ChunkCache::new(10);
        cache.insert(0, chunk(5));
        cache.insert(1, chunk(11));
        assert!(!cache.contains(1));
        assert!(
            cache.contains(0),
            "an uncacheable chunk mustn't evict others"
        );
        assert_eq!(cache.bytes(), 5);
    }

    #[test]
    fn zero_cap_caches_nothing() {
        let mut cache = ChunkCache::new(0);
        cache.insert(0, chunk(1));
        assert_eq!(cache.bytes(), 0);
        assert!(cache.get(0).is_none());
    }
}
