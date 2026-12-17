//! fastutil's open-addressing hash sets, reproduced for iteration order.
//!
//! Minecraft keeps many collections in fastutil `*OpenHashSet`/`Map`s and
//! iterates them; the order depends on the hash mixing, the table size, the
//! load factor, linear probing, backward-shift deletion and the moments the
//! table grows or shrinks. [`FastutilSet`] reproduces all of these, so it
//! iterates in exactly fastutil's order (8.5.x). A map with the same key
//! sequence iterates its keys in the same order, so a game can keep values
//! alongside (`OrderedMap` keyed lookup plus this set's order).

/// A key type with fastutil's hash mixing.
pub trait FastutilKey: Clone + Eq {
    /// `HashCommon.mix` of the key, truncated to `int` as fastutil does
    /// before masking.
    fn mix(&self) -> i32;
    /// Whether this is the key fastutil stores out of line (`0` for
    /// primitive sets, `null` for object sets).
    fn is_null_key(&self) -> bool;
}

fn mix_int(x: i32) -> i32 {
    let h = x.wrapping_mul(0x9E37_79B9_u32 as i32);
    h ^ ((h as u32) >> 16) as i32
}

fn mix_long(x: i64) -> i64 {
    let mut h = x.wrapping_mul(0x9E37_79B9_7F4A_7C15_u64 as i64);
    h ^= ((h as u64) >> 32) as i64;
    h ^ ((h as u64) >> 16) as i64
}

/// `IntOpenHashSet`.
impl FastutilKey for i32 {
    fn mix(&self) -> i32 {
        mix_int(*self)
    }
    fn is_null_key(&self) -> bool {
        *self == 0
    }
}

/// `LongOpenHashSet`.
impl FastutilKey for i64 {
    fn mix(&self) -> i32 {
        mix_long(*self) as i32
    }
    fn is_null_key(&self) -> bool {
        *self == 0
    }
}

/// A value for `ObjectOpenHashSet`, carrying its Java `hashCode()`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct JavaObject<T> {
    /// Java's `hashCode()` of the value.
    pub hash_code: i32,
    /// The value (compared with `Eq`, standing in for `equals`).
    pub value: T,
}

impl<T> JavaObject<T> {
    /// Wraps `value` with its Java hash code.
    pub fn new(hash_code: i32, value: T) -> Self {
        Self { hash_code, value }
    }
}

impl JavaObject<String> {
    /// A Java `String` (hash code computed like `String.hashCode`).
    pub fn string(s: &str) -> Self {
        Self::new(java_string_hash(s), s.to_owned())
    }
}

impl<T: Clone + Eq> FastutilKey for JavaObject<T> {
    fn mix(&self) -> i32 {
        mix_int(self.hash_code)
    }
    fn is_null_key(&self) -> bool {
        false
    }
}

/// Java's `String.hashCode()` (over UTF-16 code units).
pub fn java_string_hash(s: &str) -> i32 {
    s.encode_utf16()
        .fold(0i32, |h, c| h.wrapping_mul(31).wrapping_add(i32::from(c)))
}

const DEFAULT_INITIAL_SIZE: usize = 16;

fn array_size(expected: usize, f: f32) -> usize {
    let wanted = (expected as f64 / f64::from(f)).ceil() as usize;
    wanted.next_power_of_two().max(2)
}

fn max_fill(n: usize, f: f32) -> usize {
    ((n as f64 * f64::from(f)).ceil() as usize).min(n - 1)
}

/// A fastutil open-hash set (`IntOpenHashSet`, `LongOpenHashSet` or
/// `ObjectOpenHashSet` depending on `K`) with the default load factor.
#[derive(Clone, Debug)]
pub struct FastutilSet<K: FastutilKey> {
    key: Vec<Option<K>>,
    null_key: Option<K>,
    n: usize,
    min_n: usize,
    max_fill: usize,
    size: usize,
    f: f32,
}

impl<K: FastutilKey> Default for FastutilSet<K> {
    fn default() -> Self {
        Self::with_expected(DEFAULT_INITIAL_SIZE, 0.75)
    }
}

impl<K: FastutilKey> FastutilSet<K> {
    /// `new XOpenHashSet()`.
    pub fn new() -> Self {
        Self::default()
    }

    /// `new XOpenHashSet(expected, f)`.
    pub fn with_expected(expected: usize, f: f32) -> Self {
        assert!(f > 0.0 && f < 1.0, "load factor must be in (0, 1)");
        let n = array_size(expected, f);
        Self {
            key: vec![None; n],
            null_key: None,
            n,
            min_n: n,
            max_fill: max_fill(n, f),
            size: 0,
            f,
        }
    }

    fn mask(&self) -> usize {
        self.n - 1
    }

    fn slot(&self, k: &K) -> usize {
        (k.mix() as u32 as usize) & self.mask()
    }

    /// Number of keys.
    pub fn len(&self) -> usize {
        self.size
    }

    /// Whether the set is empty.
    pub fn is_empty(&self) -> bool {
        self.size == 0
    }

    /// Current table size (a power of two).
    pub fn capacity(&self) -> usize {
        self.n
    }

    /// `contains(k)`.
    pub fn contains(&self, k: &K) -> bool {
        if k.is_null_key() {
            return self.null_key.is_some();
        }
        let mask = self.mask();
        let mut pos = self.slot(k);
        while let Some(curr) = &self.key[pos] {
            if curr == k {
                return true;
            }
            pos = (pos + 1) & mask;
        }
        false
    }

    /// `add(k)`; returns whether the key was new.
    pub fn insert(&mut self, k: K) -> bool {
        if k.is_null_key() {
            if self.null_key.is_some() {
                return false;
            }
            self.null_key = Some(k);
        } else {
            let mask = self.mask();
            let mut pos = self.slot(&k);
            while let Some(curr) = &self.key[pos] {
                if *curr == k {
                    return false;
                }
                pos = (pos + 1) & mask;
            }
            self.key[pos] = Some(k);
        }
        let before = self.size;
        self.size += 1;
        if before >= self.max_fill {
            self.rehash(array_size(self.size + 1, self.f));
        }
        true
    }

    /// `remove(k)`; returns whether the key was present.
    pub fn remove(&mut self, k: &K) -> bool {
        if k.is_null_key() {
            if self.null_key.take().is_none() {
                return false;
            }
        } else {
            let mask = self.mask();
            let mut pos = self.slot(k);
            loop {
                match &self.key[pos] {
                    None => return false,
                    Some(curr) if curr == k => break,
                    Some(_) => pos = (pos + 1) & mask,
                }
            }
            self.shift_keys(pos);
        }
        self.size -= 1;
        if self.n > self.min_n && self.size < self.max_fill / 4 && self.n > DEFAULT_INITIAL_SIZE {
            self.rehash(self.n / 2);
        }
        true
    }

    fn shift_keys(&mut self, mut pos: usize) {
        let mask = self.mask();
        loop {
            let last = pos;
            pos = (last + 1) & mask;
            loop {
                let Some(curr) = &self.key[pos] else {
                    self.key[last] = None;
                    return;
                };
                let slot = self.slot(curr);
                let stays = if last <= pos {
                    last >= slot || slot > pos
                } else {
                    last >= slot && slot > pos
                };
                if stays {
                    break;
                }
                pos = (pos + 1) & mask;
            }
            self.key[last] = self.key[pos].take();
        }
    }

    fn rehash(&mut self, new_n: usize) {
        let mask = new_n - 1;
        let mut new_key: Vec<Option<K>> = vec![None; new_n];
        let mut i = self.n;
        let real = self.size - usize::from(self.null_key.is_some());
        for _ in 0..real {
            loop {
                i -= 1;
                if self.key[i].is_some() {
                    break;
                }
            }
            let k = self.key[i].take().expect("occupied");
            let mut pos = (k.mix() as u32 as usize) & mask;
            while new_key[pos].is_some() {
                pos = (pos + 1) & mask;
            }
            new_key[pos] = Some(k);
        }
        self.n = new_n;
        self.max_fill = max_fill(new_n, self.f);
        self.key = new_key;
    }

    /// Keys in fastutil's iteration order: the out-of-line key first, then
    /// table slots from the top down.
    pub fn iter(&self) -> impl Iterator<Item = &K> {
        self.null_key
            .iter()
            .chain(self.key.iter().rev().filter_map(Option::as_ref))
    }

    /// Removes every key (keeps the table size, like `clear()`).
    pub fn clear(&mut self) {
        self.key.iter_mut().for_each(|k| *k = None);
        self.null_key = None;
        self.size = 0;
    }
}
