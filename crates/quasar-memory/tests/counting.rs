//! The counting allocator, installed for this test binary.
use quasar_memory::CountingAllocator;

#[global_allocator]
static ALLOC: CountingAllocator = CountingAllocator::new();

#[test]
fn live_and_peak_bytes_follow_allocations() {
    // One test, so no other test thread allocates meanwhile.
    let before = ALLOC.stats();
    ALLOC.reset_peak();
    let big = vec![0u8; 4 << 20];
    let during = ALLOC.stats();
    assert!(during.live_bytes >= before.live_bytes + (4 << 20));
    assert!(during.allocations > before.allocations);
    drop(big);
    let after = ALLOC.stats();
    assert!(after.live_bytes < during.live_bytes);
    assert!(after.peak_bytes >= before.live_bytes + (4 << 20));
    let mut v: Vec<u64> = Vec::new();
    for i in 0..10_000 {
        v.push(i);
    }
    assert!(ALLOC.stats().live_bytes >= after.live_bytes + 80_000);
    drop(v);
    assert!(ALLOC.stats().deallocations > after.deallocations);
}
