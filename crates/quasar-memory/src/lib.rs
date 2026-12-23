#![doc = include_str!("../README.md")]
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
