# Scoped jobs benchmark (#84)

`cargo run --release -p quasar-jobs --example scope_benchmark`

Sums an 8M-element `u64` slice in 160 chunks, 20 rounds, comparing scoped
jobs (`JobPool::scope`, borrowing the slice) with owned jobs (each chunk
copied into its job, as `quasar-jobs` required before scopes). Measured
2026-12-18 on the 4-core cloud container used for development.

| Workers | Scoped | Owned + copy | Speed-up |
|---|---|---|---|
| 1 | 5.37 ms | 13.95 ms | 2.60x |
| 2 | 3.33 ms | 9.81 ms | 2.94x |
| 4 | 2.56 ms | 15.80 ms | 6.17x |
| 8 | 3.40 ms | 16.27 ms | 4.79x |
| sequential | 11.66 ms | | |

The scoped run with one worker beats sequential because the waiting thread
helps: it runs ready jobs itself instead of blocking, which is also what
makes nested scopes inside jobs deadlock-free. Copying the input dominates
the owned runs, which is the cost MattMC's adoption audit called out.

## One engine pool

ECS systems keep running on the executor's own worker pool
(`quasar_runtime::init_worker_pool`), because Bevy's parallel executor
schedules onto `bevy_tasks`. All other engine background work (assets,
streaming, generation, meshing, lighting) shares one `quasar-jobs` pool, the
runtime's `EngineJobs` resource (`JobsPlugin`), so subsystems stop starting
their own threads. Systems use it with `jobs.scope(...)` and borrow straight
from resources and queries.
