//! Bounded compilation caches for point-specialized brush programs and masks.
use super::*;
use std::collections::VecDeque;

pub(super) struct ProgramCache<K, const LIMIT: usize = 128, V = ShaderProgram<BrushInstance>> {
    entries: VecDeque<(K, V)>,
}
impl<K, const LIMIT: usize, V> Default for ProgramCache<K, LIMIT, V> {
    fn default() -> Self {
        Self {
            entries: VecDeque::new(),
        }
    }
}
impl<K: PartialEq, const LIMIT: usize, V: Clone> ProgramCache<K, LIMIT, V> {
    pub fn get(&mut self, key: &K) -> Option<V> {
        let index = self.entries.iter().position(|(k, _)| k == key)?;
        let entry = self.entries.remove(index).unwrap();
        let program = entry.1.clone();
        self.entries.push_back(entry);
        Some(program)
    }
    pub fn insert(&mut self, key: K, program: V) {
        if let Some(index) = self.entries.iter().position(|(k, _)| k == &key) {
            self.entries.remove(index);
        }
        self.entries.push_back((key, program));
        while self.entries.len() > LIMIT {
            self.entries.pop_front();
        }
    }
}

/// A bounded recent cache plus a weak index for programs still in use.
/// A transform-only edit can reuse the previous brush's program even if
/// the scene has more distinct fields than fit in the recent cache.
pub(super) struct LiveBrushCache<K, const LIMIT: usize = 128> {
    programs: std::collections::HashMap<K, std::sync::Weak<BrushProgram>>,
    recent: VecDeque<Arc<BrushProgram>>,
    until_sweep: usize,
}

impl<K, const LIMIT: usize> Default for LiveBrushCache<K, LIMIT> {
    fn default() -> Self {
        Self {
            programs: Default::default(),
            recent: VecDeque::new(),
            until_sweep: LIMIT.max(1),
        }
    }
}

impl<K: Eq + std::hash::Hash, const LIMIT: usize> LiveBrushCache<K, LIMIT> {
    pub fn get(&mut self, key: &K) -> Option<Arc<BrushProgram>> {
        let program = self.programs.get(key)?.upgrade()?;
        self.touch(&program);
        Some(program)
    }

    pub fn insert(&mut self, key: K, program: &Arc<BrushProgram>) {
        self.programs.insert(key, Arc::downgrade(program));
        self.touch(program);
    }

    fn touch(&mut self, program: &Arc<BrushProgram>) {
        if let Some(index) = self.recent.iter().position(|p| Arc::ptr_eq(p, program)) {
            self.recent.remove(index);
        }
        self.recent.push_back(program.clone());
        if self.recent.len() > LIMIT {
            self.recent.pop_front();
        }

        // Sweep on hits too: a large scene can close while a single field
        // remains animated. Space scans by the index size to amortize cost.
        self.until_sweep -= 1;
        if self.until_sweep == 0 {
            self.programs.retain(|_, p| p.strong_count() != 0);
            if self.programs.capacity() > 4 * self.programs.len().max(LIMIT) {
                self.programs.shrink_to_fit();
            }
            self.until_sweep = self.programs.len().max(LIMIT).max(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evicted_programs_are_reusable_only_while_owned() {
        let mut cache = LiveBrushCache::<usize, 2>::default();
        let make = || BrushProgram::new(FREEFORM, MESH).unwrap();
        let held = make();
        let dropped = make();
        let weak = Arc::downgrade(&dropped);
        cache.insert(1, &held);
        cache.insert(2, &dropped);
        drop(dropped);
        cache.insert(3, &make());
        assert_eq!(cache.get(&1).unwrap().id(), held.id());
        assert!(weak.upgrade().is_none());
        assert!(cache.get(&2).is_none());
        for _ in 0..4 {
            cache.get(&1).unwrap();
        }
        assert_eq!(cache.programs.len(), 2);
        assert_eq!(cache.recent.len(), 2);
    }
}
