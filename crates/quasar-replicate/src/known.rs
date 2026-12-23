//! Who is told of what.
use quasar_core::FxHashMap;
use std::hash::Hash;

/// What one player knows of. Things come into it when they are near enough
/// and leave it when they are further away or gone, so that a big world with
/// many players stays cheap.
///
/// ```
/// # use quasar_replicate::Known;
/// # struct Thing { id: u32, away: f64 }
/// # let things = [Thing { id: 1, away: 30.0 }, Thing { id: 2, away: 5.0 }];
/// # let mut player = Known::default();
/// let news = player.look(&things, |thing| (thing.id, thing.away, 100.0));
/// for thing in news.new.into_iter().take(20) {
///     // Tell the player all about it, and later only what changes.
///     player.add(thing.id);
/// }
/// # assert!(player.has(&1) && news.gone.is_empty());
/// ```
#[derive(Clone, Debug)]
pub struct Known<K> {
    /// Each with the number of the last look that found it near.
    near: FxHashMap<K, u32>,
    looks: u32,
}

/// What [`Known::look`] found.
#[derive(Clone, Debug, PartialEq)]
pub struct Look<K, T> {
    /// The player doesn't know these any more.
    pub gone: Vec<K>,
    /// To be told of, the nearest first. Only what is [added](Known::add) is
    /// known: the rest comes again next time.
    pub new: Vec<T>,
}

/// A little further than its reach a thing stays known, so that it doesn't
/// come and go.
const STAYS: f64 = 1.1;

impl<K> Default for Known<K> {
    fn default() -> Self {
        Self {
            near: FxHashMap::default(),
            looks: 0,
        }
    }
}

impl<K: Copy + Eq + Hash> Known<K> {
    /// Compares what there is with what the player knows. `about` tells of
    /// each thing: its key, how far away it is (`INFINITY` for what
    /// is out of reach), and up to where one gets it.
    pub fn look<T>(
        &mut self,
        things: impl IntoIterator<Item = T>,
        about: impl Fn(&T) -> (K, f64, f64),
    ) -> Look<K, T> {
        self.looks = self.looks.wrapping_add(1);
        let now = self.looks;
        let mut new = Vec::new();
        for thing in things {
            let (key, away, reach) = about(&thing);
            if let Some(last) = self.near.get_mut(&key) {
                // Times that, a reach without end takes in everything.
                if away <= (reach * STAYS).min(f64::MAX) {
                    *last = now;
                }
            } else if away <= reach {
                new.push((away, thing));
            }
        }
        new.sort_by(|a, b| a.0.total_cmp(&b.0));
        let gone = self.near.extract_if(|_, last| *last != now);
        let gone = gone.map(|(key, _)| key).collect();
        Look {
            gone,
            new: new.into_iter().map(|(_, thing)| thing).collect(),
        }
    }

    pub fn add(&mut self, key: K) {
        self.near.insert(key, self.looks);
    }

    pub fn has(&self, key: &K) -> bool {
        self.near.contains_key(key)
    }

    pub fn clear(&mut self) {
        self.near.clear();
    }

    pub fn iter(&self) -> impl Iterator<Item = &K> {
        self.near.keys()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn near_things_come_first_and_dont_flicker() {
        let mut known = Known::default();
        let at = |away: [f64; 3]| [('a', away[0]), ('b', away[1]), ('c', away[2])];
        let about = |t: &(char, f64)| (t.0, t.1, 10.0);
        let look = known.look(at([9.0, 3.0, 12.0]), about);
        assert_eq!(
            (look.new, look.gone),
            (vec![('b', 3.0), ('a', 9.0)], vec![])
        );
        known.add('b');
        // There was no room for the other one yet.
        let look = known.look(at([9.0, 10.5, 12.0]), about);
        assert_eq!((look.new, look.gone), (vec![('a', 9.0)], vec![]));
        let look = known.look(at([20.0, 11.5, 12.0]), about);
        assert_eq!((look.new, look.gone), (vec![], vec!['b']));
        assert!(!known.has(&'b'));
    }
}
