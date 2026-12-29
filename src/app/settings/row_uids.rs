//! Stable per-row widget uids aligned with shifting list rows.

use std::collections::HashMap;
use std::hash::Hash;

/// Row uids for one field-key namespace; each instance owns its uid counter.
#[derive(Debug, Clone, Default)]
pub(crate) struct RowUidMap<K> {
    map: HashMap<K, Vec<u64>>,
    next_uid: u64,
}

impl<K: Eq + Hash> RowUidMap<K> {
    pub(crate) fn clear(&mut self) {
        self.map.clear();
    }

    pub(crate) fn remove_key(&mut self, key: &K) {
        self.map.remove(key);
    }

    pub(crate) fn get(&self, key: &K, index: usize) -> Option<u64> {
        self.map.get(key)?.get(index).copied()
    }

    pub(crate) fn uids(&self, key: &K) -> &[u64] {
        self.map.get(key).map(Vec::as_slice).unwrap_or(&[])
    }

    /// Ensure a parallel uid list of `len`, minting uids only for appended rows.
    pub(crate) fn sync(&mut self, key: K, len: usize) -> Vec<u64> {
        let ids = self.map.entry(key).or_default();
        while ids.len() < len {
            self.next_uid = self.next_uid.wrapping_add(1);
            ids.push(self.next_uid);
        }
        ids.truncate(len);
        ids.clone()
    }

    pub(crate) fn resolve(&self, uid: u64) -> Option<(K, usize)>
    where
        K: Clone,
    {
        self.map.iter().find_map(|(key, ids)| {
            ids.iter()
                .position(|&id| id == uid)
                .map(|index| (key.clone(), index))
        })
    }

    pub(crate) fn remove(&mut self, key: &K, index: usize) {
        if let Some(ids) = self.map.get_mut(key)
            && index < ids.len()
        {
            ids.remove(index);
        }
    }

    /// Move one row and its uid together, matching `remove(from)` + `insert(to, item)`.
    /// A length mismatch clears the uids for the next `sync` to re-mint.
    pub(crate) fn move_item<T>(&mut self, key: &K, items: &mut Vec<T>, from: usize, to: usize) {
        if from == to || from >= items.len() || to >= items.len() {
            return;
        }
        let item = items.remove(from);
        items.insert(to, item);
        match self.map.get_mut(key) {
            Some(ids) if ids.len() == items.len() => {
                let id = ids.remove(from);
                ids.insert(to, id);
            }
            Some(ids) => ids.clear(),
            None => {}
        }
    }

    /// Drop keys whose uid list is empty (every row under it was filtered out).
    pub(crate) fn prune_empty(&mut self) {
        self.map.retain(|_, ids| !ids.is_empty());
    }

    /// Retain items and their parallel uids with the same predicate.
    pub(crate) fn retain<T>(&mut self, key: &K, items: &mut Vec<T>, keep: impl Fn(&T) -> bool) {
        match self.map.get_mut(key) {
            Some(ids) if items.len() == ids.len() => {
                let (kept_items, kept_ids): (Vec<_>, Vec<_>) = items
                    .drain(..)
                    .zip(ids.drain(..))
                    .filter(|(item, _)| keep(item))
                    .unzip();
                *items = kept_items;
                *ids = kept_ids;
            }
            Some(ids) => {
                items.retain(keep);
                ids.clear();
            }
            None => items.retain(keep),
        }
    }
}
