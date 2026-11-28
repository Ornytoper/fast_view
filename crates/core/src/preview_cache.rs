use std::{
    collections::{HashMap, VecDeque},
    path::PathBuf,
};

use crate::render::RenderedPreview;

/// Ключ кэша привязан к версии файла: путь + mtime + размер.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CacheKey {
    pub path: PathBuf,
    pub modified_ms: u64,
    pub size: u64,
}

/// LRU-кэш превью с бюджетом в байтах.
pub struct PreviewCache {
    budget: usize,
    used: usize,
    order: VecDeque<CacheKey>,
    entries: HashMap<CacheKey, (RenderedPreview, usize)>,
}

impl PreviewCache {
    pub fn new(budget: usize) -> Self {
        Self {
            budget,
            used: 0,
            order: VecDeque::new(),
            entries: HashMap::new(),
        }
    }

    pub fn get(&mut self, key: &CacheKey) -> Option<RenderedPreview> {
        let value = self.entries.get(key).map(|(value, _)| value.clone())?;
        self.touch(key);
        Some(value)
    }

    pub fn insert(&mut self, key: CacheKey, value: RenderedPreview) {
        let weight = value.weight();
        if weight > self.budget {
            return;
        }

        if let Some((_, previous)) = self.entries.remove(&key) {
            self.used -= previous;
            self.order.retain(|existing| existing != &key);
        }

        while self.used + weight > self.budget {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if let Some((_, old_weight)) = self.entries.remove(&oldest) {
                self.used -= old_weight;
            }
        }

        self.used += weight;
        self.order.push_back(key.clone());
        self.entries.insert(key, (value, weight));
    }

    pub fn used(&self) -> usize {
        self.used
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn touch(&mut self, key: &CacheKey) {
        self.order.retain(|existing| existing != key);
        self.order.push_back(key.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preview::TextPreview;

    fn key(name: &str, size: u64) -> CacheKey {
        CacheKey {
            path: PathBuf::from(format!("/tmp/{name}")),
            modified_ms: 1,
            size,
        }
    }

    fn text(preview: &str) -> RenderedPreview {
        RenderedPreview::Text {
            text: TextPreview {
                text: preview.to_string(),
                encoding: "UTF-8".into(),
                truncated: false,
                size: preview.len() as u64,
                note: None,
            },
            mime: "text/plain".into(),
        }
    }

    #[test]
    fn returns_cached_value() {
        let mut cache = PreviewCache::new(4096);
        cache.insert(key("a", 1), text("hello"));
        assert!(cache.get(&key("a", 1)).is_some());
        assert!(
            cache.get(&key("a", 2)).is_none(),
            "версия файла учитывается"
        );
    }

    #[test]
    fn evicts_least_recently_used() {
        let mut cache = PreviewCache::new(900);
        cache.insert(key("a", 1), text(&"a".repeat(200)));
        cache.insert(key("b", 1), text(&"b".repeat(200)));
        cache.insert(key("c", 1), text(&"c".repeat(200)));

        // a и b использовались раньше, c — последний.
        assert!(cache.get(&key("b", 1)).is_some());

        cache.insert(key("d", 1), text(&"d".repeat(200)));

        assert!(cache.get(&key("a", 1)).is_none(), "самый старый вытеснен");
        assert!(
            cache.get(&key("b", 1)).is_some(),
            "недавно использованный жив"
        );
        assert!(cache.get(&key("c", 1)).is_some());
        assert!(cache.get(&key("d", 1)).is_some());
    }

    #[test]
    fn skips_entries_larger_than_budget() {
        let mut cache = PreviewCache::new(256);
        cache.insert(key("huge", 1), text(&"x".repeat(1024)));
        assert!(cache.is_empty());
        assert_eq!(cache.used(), 0);
    }

    #[test]
    fn replacement_updates_budget() {
        let mut cache = PreviewCache::new(4096);
        cache.insert(key("a", 1), text(&"x".repeat(100)));
        let first = cache.used();
        cache.insert(key("a", 1), text(&"x".repeat(10)));
        assert!(cache.used() < first);
        assert_eq!(cache.len(), 1);
    }

    #[test]
    fn never_exceeds_budget() {
        let mut cache = PreviewCache::new(1024);
        for index in 0..50 {
            cache.insert(key(&format!("file-{index}"), 1), text(&"x".repeat(100)));
            assert!(cache.used() <= 1024, "бюджет превышен на шаге {index}");
        }
        assert!(!cache.is_empty());
        assert!(cache.len() < 50);
    }

    #[test]
    fn get_moves_entry_to_recent() {
        let mut cache = PreviewCache::new(800);
        cache.insert(key("a", 1), text(&"a".repeat(200)));
        cache.insert(key("b", 1), text(&"b".repeat(200)));
        assert!(cache.get(&key("a", 1)).is_some());
        cache.insert(key("c", 1), text(&"c".repeat(200)));
        assert!(cache.get(&key("b", 1)).is_none(), "b стал самым старым");
        assert!(cache.get(&key("a", 1)).is_some());
    }
}
