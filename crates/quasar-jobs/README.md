# quasar-jobs

A pool of threads for background work, with priorities, dependencies, progress and
cancellation. Its threads can let the rest of the program go first.

```rust
use quasar_jobs::{JobError, JobPool, JobPoolConfig};

let pool = JobPool::new(JobPoolConfig::new(4, 1024)).unwrap();
let job = pool.spawn(|_| Ok::<_, JobError>((1..=100_u64).sum::<u64>())).unwrap();

// In a game, check `job.try_take()` each frame instead of waiting.
assert_eq!(job.wait().unwrap(), 5050);
```

```toml
quasar-jobs = { git = "https://github.com/HungLo2020/Quasar" }
```

`pool.scope` splits one calculation over the threads and can borrow local variables. A pool
without threads (`JobPool::manual()`) runs jobs when you say so, for tests. The feature
`diagnostics` logs jobs.

`parallel` works on each item of a list on all processors right away, without a pool.

Guide: [Background jobs](../../docs/jobs.md)
