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
