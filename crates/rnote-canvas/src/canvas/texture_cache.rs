use rnote_frame::TextureId;
use std::collections::HashMap;

/// GPU-side values keyed by [`TextureId`], evicted once unused for more than `max_idle_frames`.
#[derive(Debug)]
pub struct TextureCache<T> {
    entries: HashMap<TextureId, Entry<T>>,
    max_idle_frames: u64,
}

#[derive(Debug)]
struct Entry<T> {
    value: T,
    last_used: u64,
}

impl<T> TextureCache<T> {
    pub fn new(max_idle_frames: u64) -> Self {
        Self {
            entries: HashMap::new(),
            max_idle_frames,
        }
    }

    /// Marks `id` as used in frame `now`, creating its value with `create` on first use.
    pub fn touch_or_insert_with(&mut self, id: TextureId, now: u64, create: impl FnOnce() -> T) {
        self.entries
            .entry(id)
            .and_modify(|entry| entry.last_used = now)
            .or_insert_with(|| Entry {
                value: create(),
                last_used: now,
            });
    }

    pub fn get(&self, id: TextureId) -> Option<&T> {
        self.entries.get(&id).map(|entry| &entry.value)
    }

    pub fn evict(&mut self, now: u64) {
        let max_idle = self.max_idle_frames;
        self.entries
            .retain(|_, entry| now.saturating_sub(entry.last_used) <= max_idle);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_once_per_id() {
        let mut cache = TextureCache::new(2);
        let id = TextureId::next();
        let mut created = 0;
        for frame in 0..5 {
            cache.touch_or_insert_with(id, frame, || {
                created += 1;
                frame
            });
        }
        assert_eq!(created, 1);
        assert_eq!(cache.get(id), Some(&0));
    }

    #[test]
    fn evicts_entries_idle_for_too_long() {
        let mut cache = TextureCache::new(2);
        let (kept, dropped) = (TextureId::next(), TextureId::next());
        cache.touch_or_insert_with(kept, 0, || ());
        cache.touch_or_insert_with(dropped, 0, || ());
        for frame in 1..=3 {
            cache.touch_or_insert_with(kept, frame, || ());
            cache.evict(frame);
        }
        assert!(cache.get(kept).is_some());
        assert!(cache.get(dropped).is_none());
    }

    #[test]
    fn keeps_entries_within_idle_budget() {
        let mut cache = TextureCache::new(2);
        let id = TextureId::next();
        cache.touch_or_insert_with(id, 10, || ());
        cache.evict(12);
        assert!(cache.get(id).is_some());
    }
}
