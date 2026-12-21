use std::{
    collections::{BTreeSet, HashMap},
    hash::Hash,
};
// Each live record has one expiry and one admission index entry.
// Re-training an older observation changes its admission order, not its timestamp.
pub(super) struct Store<K, V, I = ()> {
    keys: HashMap<K, u64>,
    rows: HashMap<u64, (K, V, Vec<I>, u64)>,
    order: BTreeSet<u64>,
    expiry: BTreeSet<(u64, u64)>,
    index: HashMap<I, Vec<u64>>,
    limit: usize,
    ttl: f64,
    inclusive: bool,
    pub serial: u64,
    pub evictions: usize,
}
fn ordered(t: f64) -> u64 {
    let b = t.to_bits();
    if t.is_sign_negative() {
        !b
    } else {
        b ^ (1 << 63)
    }
}
impl<K: Clone + Eq + Hash, V, I: Clone + Eq + Hash> Store<K, V, I> {
    pub fn new(limit: usize, ttl: f64, inclusive: bool) -> Self {
        Self {
            limit,
            ttl,
            inclusive,
            keys: HashMap::new(),
            rows: HashMap::new(),
            order: BTreeSet::new(),
            expiry: BTreeSet::new(),
            index: HashMap::new(),
            serial: 0,
            evictions: 0,
        }
    }
    pub fn len(&self) -> usize {
        self.rows.len()
    }
    pub fn get(&self, k: &K) -> Option<&V> {
        Some(&self.rows[self.keys.get(k)?].1)
    }
    pub fn ordered(&self) -> impl Iterator<Item = (u64, &V)> {
        self.order.iter().map(|id| (*id, &self.rows[id].1))
    }
    pub fn get_mut(&mut self, k: &K) -> Option<&mut V> {
        Some(&mut self.rows.get_mut(self.keys.get(k)?)?.1)
    }
    pub fn keys(&self, i: &I) -> Vec<K> {
        self.index
            .get(i)
            .into_iter()
            .flatten()
            .map(|id| self.rows[id].0.clone())
            .collect()
    }
    pub fn all_keys(&self) -> impl Iterator<Item = &K> {
        self.keys.keys()
    }
    pub fn values(&self) -> impl Iterator<Item = &V> {
        self.rows.values().map(|r| &r.1)
    }
    pub fn group(&self, i: &I) -> impl Iterator<Item = (u64, &V)> {
        self.index
            .get(i)
            .into_iter()
            .flatten()
            .map(|id| (*id, &self.rows[id].1))
    }
    pub fn remove(&mut self, k: &K) -> Option<V> {
        let id = *self.keys.get(k)?;
        Some(self.delete(id))
    }
    fn delete(&mut self, id: u64) -> V {
        let (k, v, idx, t) = self.rows.remove(&id).unwrap();
        self.keys.remove(&k);
        self.order.remove(&id);
        self.expiry.remove(&(t, id));
        for i in idx {
            let a = self.index.get_mut(&i).unwrap();
            a.remove(a.binary_search(&id).unwrap());
            if a.is_empty() {
                self.index.remove(&i);
            }
        }
        v
    }
    // Expose the record whose evidence will disappear during admission.
    pub fn displaced(&self, k: &K) -> Option<(&K, &V)> {
        let id = self.keys.get(k).or_else(|| {
            if self.len() >= self.limit {
                self.order.first()
            } else {
                None
            }
        })?;
        let r = &self.rows[id];
        Some((&r.0, &r.1))
    }
    pub fn put(&mut self, k: K, v: V, t: f64, idx: impl Into<Vec<I>>) {
        self.remove(&k);
        self.serial += 1;
        let id = self.serial;
        let idx = idx.into();
        for i in &idx {
            self.index.entry(i.clone()).or_default().push(id)
        }
        self.keys.insert(k.clone(), id);
        self.order.insert(id);
        self.expiry.insert((ordered(t), id));
        self.rows.insert(id, (k, v, idx, ordered(t)));
        if self.len() > self.limit {
            self.delete(*self.order.first().unwrap());
            self.evictions += 1
        }
    }
    pub fn prune(&mut self, now: f64, back: bool) {
        if back {
            while let Some(&(t, id)) = self.expiry.last() {
                if t <= ordered(now) {
                    break;
                }
                self.delete(id);
            }
        }
        while let Some(&(t, id)) = self.expiry.first() {
            let at = f64::from_bits(if t >> 63 == 0 { !t } else { t ^ (1 << 63) });
            let deadline = at + self.ttl;
            if deadline > now || (!self.inclusive && deadline == now) {
                break;
            }
            self.delete(id);
        }
    }
    pub fn discard(&mut self, f: impl Fn(&K, &V) -> bool) {
        let ids: Vec<_> = self
            .rows
            .iter()
            .filter_map(|(&id, (k, v, ..))| f(k, v).then_some(id))
            .collect();
        for id in ids {
            self.delete(id);
        }
    }
}
