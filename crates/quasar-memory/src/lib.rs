//! Optional memory tools for Quasar games.
//!
//! Nothing here replaces the global allocator unless a game opts in, and
//! everything but [`CountingAllocator`] is safe Rust.
//!
//! * [`Pool`]: a generational slot pool. [`Handle`]s are small `Copy`
//!   values; a handle to a removed slot never reaches the slot's next
//!   occupant ([`Pool::get`] returns `None`).
//! * [`Arena`]: values that live until the next [`Arena::reset`] (a frame,
//!   a level). Resetting invalidates every [`ArenaIndex`] at once, keeping
//!   the storage.
//! * [`VecPool`]: reusable `Vec<T>` scratch buffers, so per-frame lists stop
//!   allocating once warmed up.
//! * [`MemoryBudget`]: named byte budgets with current and peak use,
//!   thread-safe, with RAII [`BudgetCharge`]s and over-budget reports.
//! * [`CountingAllocator`] (feature `counting-alloc`): wraps the system
//!   allocator and counts live and peak heap bytes, for budget checks.
//!
//! When to use which is measured in `docs/memory.md`
//! (`cargo run --release -p quasar-memory --example memory_benchmark`):
//! plain `Vec` and `Box` win more often than one might expect.

#![deny(unsafe_code)]

mod arena;
mod budget;
#[cfg(feature = "counting-alloc")]
#[allow(unsafe_code)]
mod counting;
mod pool;
mod vec_pool;

pub use arena::{Arena, ArenaIndex};
pub use budget::{
    BudgetCategory, BudgetCharge, BudgetReport, CategoryReport, MemoryBudget, OverBudget,
};
#[cfg(feature = "counting-alloc")]
pub use counting::{AllocationStats, CountingAllocator};
pub use pool::{Handle, Pool, PoolFull};
pub use vec_pool::{PooledVec, VecPool, VecPoolStats};
