//! Pools and arenas: stale handles, reuse, limits, and a randomized model
//! check.
use quasar_memory::{Arena, Handle, Pool, PoolFull, VecPool};
use std::collections::BTreeMap;

#[test]
fn stale_handles_never_reach_a_reused_slot() {
    let mut pool = Pool::new();
    let a = pool.insert("a");
    assert_eq!(pool.remove(a), Some("a"));
    let b = pool.insert("b");
    assert_eq!(a.index(), b.index(), "the slot is reused");
    assert_ne!(a, b);
    assert_eq!(pool.get(a), None);
    assert_eq!(pool.remove(a), None);
    assert_eq!(pool[b], "b");
    assert_eq!(Handle::<&str>::from_bits(b.to_bits()), b);
}

#[test]
fn a_slot_whose_generation_would_wrap_is_retired() {
    let mut pool = Pool::new();
    let h = pool.insert(1);
    let h = pool.debug_set_generation(h, u32::MAX).unwrap();
    assert_eq!(pool.remove(h), Some(1));
    let next = pool.insert(2);
    assert_ne!(next.index(), h.index(), "a retired slot is never reused");
    assert_eq!(pool.get(h), None);
    assert_eq!(pool.slot_count(), 2);
}

#[test]
fn limits_give_the_value_back() {
    let mut pool = Pool::with_limit(2);
    pool.insert(1);
    let b = pool.insert(2);
    assert_eq!(pool.try_insert(3), Err(PoolFull(3)));
    pool.remove(b);
    assert!(pool.try_insert(3).is_ok());
}

#[test]
fn clear_and_retain_invalidate_handles() {
    let mut pool = Pool::new();
    let hs: Vec<_> = (0..10).map(|i| pool.insert(i)).collect();
    pool.retain(|_, v| *v % 2 == 0);
    assert_eq!(pool.len(), 5);
    for (i, h) in hs.iter().enumerate() {
        assert_eq!(pool.contains(*h), i % 2 == 0);
    }
    pool.clear();
    assert!(pool.is_empty());
    assert!(hs.iter().all(|h| !pool.contains(*h)));
    // Slots are reused after clear.
    let slots = pool.slot_count();
    for i in 0..10 {
        pool.insert(i);
    }
    assert_eq!(pool.slot_count(), slots);
}

/// A tiny deterministic generator for the model check.
struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0 >> 33
    }
}

#[test]
fn random_operations_match_a_map_model() {
    for seed in 0..20 {
        let mut rng = Lcg(seed);
        let mut pool = Pool::with_limit(64);
        let mut model: BTreeMap<u64, u64> = BTreeMap::new();
        let mut live: Vec<Handle<u64>> = Vec::new();
        let mut dead: Vec<Handle<u64>> = Vec::new();
        for step in 0..5000u64 {
            match rng.next() % 4 {
                0 | 1 => match pool.try_insert(step) {
                    Ok(h) => {
                        assert!(model.insert(h.to_bits(), step).is_none());
                        live.push(h);
                    }
                    Err(PoolFull(v)) => assert_eq!((v, pool.len()), (step, 64)),
                },
                2 if !live.is_empty() => {
                    let h = live.swap_remove(rng.next() as usize % live.len());
                    assert_eq!(pool.remove(h), model.remove(&h.to_bits()));
                    dead.push(h);
                }
                _ if !live.is_empty() => {
                    let h = live[rng.next() as usize % live.len()];
                    *pool.get_mut(h).unwrap() += 1;
                    *model.get_mut(&h.to_bits()).unwrap() += 1;
                }
                _ => {}
            }
            assert_eq!(pool.len(), model.len());
        }
        for h in &dead {
            assert_eq!(pool.get(*h), None, "seed {seed}: a stale handle resolved");
        }
        let from_pool: BTreeMap<u64, u64> = pool.iter().map(|(h, v)| (h.to_bits(), *v)).collect();
        assert_eq!(from_pool, model);
    }
}

#[test]
fn arenas_invalidate_every_index_on_reset_and_keep_storage() {
    let mut arena = Arena::with_capacity(4);
    let a = arena.alloc(String::from("frame one"));
    arena.alloc(String::from("x"));
    let capacity = arena.capacity();
    arena.reset();
    assert_eq!(arena.get(a), None);
    let b = arena.alloc(String::from("frame two"));
    assert_eq!(arena.get(b).map(String::as_str), Some("frame two"));
    assert_eq!(arena.capacity(), capacity);
    assert_eq!((arena.epoch(), arena.peak()), (1, 2));
    for i in 0..100 {
        arena.alloc(i.to_string());
    }
    arena.reset_and_shrink(8);
    assert!(arena.capacity() <= 8);
}

#[test]
fn vec_pools_reuse_buffers_across_threads_and_drop_spikes() {
    let pool = VecPool::<u64>::new(16, 1024);
    std::thread::scope(|s| {
        for t in 0..8 {
            let pool = pool.clone();
            s.spawn(move || {
                for frame in 0..200u64 {
                    let mut v = pool.take();
                    v.extend((0..64).map(|i| i + frame + t));
                    assert_eq!(v.len(), 64);
                }
            });
        }
    });
    let stats = pool.stats();
    assert_eq!(stats.reused + stats.created, 1600);
    assert!(stats.created <= 16, "{stats:?}");
    // A spike past max_capacity is not kept.
    {
        let mut big = pool.take();
        big.resize(4096, 0);
    }
    assert!(pool.stats().discarded >= 1);
    let kept = pool.take().into_inner();
    assert!(kept.capacity() <= 1024);
    pool.trim();
    assert_eq!(pool.stats().idle, 0);
}

#[test]
fn vec_pool_reuses_shared_buffers_only_after_the_last_reader_drops() {
    use std::sync::Arc;

    let pool = VecPool::<u8>::new(2, 64);
    let mut first = pool.take();
    first.extend([1, 2, 3, 4]);
    let allocation = first.as_ptr();
    let shared = Arc::new(first);
    let reader = Arc::clone(&shared);
    drop(shared);

    // Simulate preparing the next frame while an earlier frame still reads
    // its packed bytes. The first allocation is not idle yet.
    let mut second = pool.take();
    second.extend([5, 6, 7, 8]);
    assert_eq!(reader.as_slice(), &[1, 2, 3, 4]);
    assert_ne!(second.as_ptr(), allocation);
    assert_eq!((pool.stats().created, pool.stats().idle), (2, 0));

    drop(reader);
    assert_eq!(pool.stats().idle, 1);
    let reused = pool.take();
    assert!(reused.is_empty());
    assert_eq!(reused.as_ptr(), allocation);
    assert_eq!(second.as_slice(), &[5, 6, 7, 8]);
    assert_eq!((pool.stats().reused, pool.stats().created), (1, 2));
}

#[test]
fn vec_pool_enforces_capacity_and_idle_limits_independently() {
    let buffer = Vec::<u8>::with_capacity(16);
    let capacity = buffer.capacity();
    let pool = VecPool::<u8>::new(1, capacity);
    let mut exact = pool.take();
    *exact = buffer;
    let allocation = exact.as_ptr();
    let mut second = pool.take();
    second.push(1);
    assert!(second.capacity() <= capacity);
    let mut oversized = pool.take();
    oversized.reserve_exact(capacity + 1);

    // The oversized loan is discarded even while the idle pool is empty.
    drop(oversized);
    assert_eq!((pool.stats().discarded, pool.stats().idle), (1, 0));
    // An allocation exactly at the capacity limit is retained.
    drop(exact);
    assert_eq!((pool.stats().discarded, pool.stats().idle), (1, 1));
    // A small allocation cannot exceed the idle count limit.
    drop(second);
    assert_eq!((pool.stats().discarded, pool.stats().idle), (2, 1));

    let reused = pool.take();
    assert_eq!(reused.capacity(), capacity);
    assert_eq!(reused.as_ptr(), allocation);
    assert_eq!((pool.stats().created, pool.stats().reused), (3, 1));
}

#[test]
fn vec_pool_transfer_and_trim_leave_active_buffers_owned_by_callers() {
    let pool = VecPool::<u8>::new(2, 64);
    let mut loan = pool.take();
    loan.extend([1, 2, 3]);
    let allocation = loan.as_ptr();
    let owned = loan.into_inner();
    assert_eq!(owned, [1, 2, 3]);
    assert_eq!(owned.as_ptr(), allocation);
    assert_eq!(pool.stats().idle, 0);

    let mut active = pool.take();
    active.extend([4, 5, 6]);
    let mut idle = pool.take();
    idle.push(7);
    drop(idle);
    assert_eq!(pool.stats().idle, 1);
    pool.trim();
    assert_eq!(pool.stats().idle, 0);
    assert_eq!(active.as_slice(), &[4, 5, 6]);
    assert_eq!(owned, [1, 2, 3]);

    drop(active);
    assert_eq!(pool.stats().idle, 1);
    let reused = pool.take();
    assert!(reused.is_empty());
    assert_eq!(pool.stats().reused, 1);
    assert_eq!(owned, [1, 2, 3]);
}
