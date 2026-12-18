//! Named memory budgets.
use std::collections::BTreeMap;
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};

#[derive(Default)]
struct Category {
    /// 0: unlimited.
    limit: AtomicU64,
    current: AtomicU64,
    peak: AtomicU64,
    refusals: AtomicU64,
    overruns: AtomicU64,
}

impl Category {
    fn add(&self, bytes: u64) -> u64 {
        let now = self.current.fetch_add(bytes, Ordering::AcqRel) + bytes;
        self.peak.fetch_max(now, Ordering::AcqRel);
        let limit = self.limit.load(Ordering::Acquire);
        if limit != 0 && now > limit {
            self.overruns.fetch_add(1, Ordering::AcqRel);
        }
        now
    }

    fn sub(&self, bytes: u64) {
        self.current.fetch_sub(bytes, Ordering::AcqRel);
    }
}

/// A refused [`MemoryBudget::try_charge`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OverBudget {
    pub category: String,
    pub requested: u64,
    pub current: u64,
    pub limit: u64,
}

impl fmt::Display for OverBudget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}: {} more bytes would exceed {} (using {})",
            self.category, self.requested, self.limit, self.current
        )
    }
}

impl std::error::Error for OverBudget {}

/// One category in a [`BudgetReport`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CategoryReport {
    pub name: String,
    /// `None`: unlimited.
    pub limit: Option<u64>,
    pub current: u64,
    pub peak: u64,
    /// Refused [`MemoryBudget::try_charge`] calls.
    pub refusals: u64,
    /// [`MemoryBudget::charge`] calls that went over the limit.
    pub overruns: u64,
}

impl CategoryReport {
    /// Whether the peak went over the limit.
    pub fn exceeded(&self) -> bool {
        self.limit.is_some_and(|l| self.peak > l)
    }
}

/// Every category, by name.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BudgetReport {
    pub categories: Vec<CategoryReport>,
}

impl BudgetReport {
    /// Categories whose peak exceeded their limit.
    pub fn exceeded(&self) -> Vec<&CategoryReport> {
        self.categories.iter().filter(|c| c.exceeded()).collect()
    }

    /// One line per category: `name current/limit (peak P)`.
    pub fn to_text(&self) -> String {
        let mut out = String::new();
        for c in &self.categories {
            let limit = c.limit.map_or("unlimited".to_owned(), |l| l.to_string());
            out.push_str(&format!(
                "{} {}/{} (peak {}){}\n",
                c.name,
                c.current,
                limit,
                c.peak,
                if c.exceeded() { " OVER" } else { "" }
            ));
        }
        out
    }
}

/// Named byte budgets ("textures", "chunk meshes", "audio"), shared across
/// threads (clones share state). Code charges what it allocates and gets a
/// [`BudgetCharge`] that gives the bytes back when dropped.
///
/// ```
/// use quasar_memory::MemoryBudget;
/// let budget = MemoryBudget::new();
/// budget.set_limit("meshes", 1000);
/// let a = budget.try_charge("meshes", 600).unwrap();
/// assert!(budget.try_charge("meshes", 600).is_err());
/// drop(a);
/// assert!(budget.try_charge("meshes", 600).is_ok());
/// assert_eq!(budget.report().categories[0].peak, 600);
/// ```
#[derive(Clone, Default)]
pub struct MemoryBudget {
    categories: Arc<RwLock<BTreeMap<String, Arc<Category>>>>,
}

impl fmt::Debug for MemoryBudget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("MemoryBudget").field(&self.report()).finish()
    }
}

impl MemoryBudget {
    pub fn new() -> Self {
        Self::default()
    }

    fn category(&self, name: &str) -> Arc<Category> {
        if let Some(c) = self
            .categories
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(name)
        {
            return c.clone();
        }
        self.categories
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .entry(name.to_owned())
            .or_default()
            .clone()
    }

    /// Sets a category's limit in bytes (`0`: unlimited).
    pub fn set_limit(&self, name: &str, bytes: u64) {
        self.category(name).limit.store(bytes, Ordering::Release);
    }

    /// Charges `bytes` if they fit under the limit.
    pub fn try_charge(&self, name: &str, bytes: u64) -> Result<BudgetCharge, OverBudget> {
        try_charge(&self.category(name), name, bytes)
    }

    /// A handle to one category, for hot paths: it skips the name lookup
    /// (about a third of [`Self::try_charge`]'s cost).
    pub fn category_handle(&self, name: &str) -> BudgetCategory {
        BudgetCategory {
            name: name.to_owned(),
            category: self.category(name),
        }
    }

    /// Charges `bytes` even over the limit (counted as an overrun).
    pub fn charge(&self, name: &str, bytes: u64) -> BudgetCharge {
        let category = self.category(name);
        category.add(bytes);
        BudgetCharge { category, bytes }
    }

    /// Bytes charged now.
    pub fn current(&self, name: &str) -> u64 {
        self.category(name).current.load(Ordering::Acquire)
    }

    /// Starts peaks over from the current use.
    pub fn reset_peaks(&self) {
        for c in self
            .categories
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .values()
        {
            c.peak
                .store(c.current.load(Ordering::Acquire), Ordering::Release);
        }
    }

    pub fn report(&self) -> BudgetReport {
        BudgetReport {
            categories: self
                .categories
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .map(|(name, c)| CategoryReport {
                    name: name.clone(),
                    limit: Some(c.limit.load(Ordering::Acquire)).filter(|l| *l != 0),
                    current: c.current.load(Ordering::Acquire),
                    peak: c.peak.load(Ordering::Acquire),
                    refusals: c.refusals.load(Ordering::Acquire),
                    overruns: c.overruns.load(Ordering::Acquire),
                })
                .collect(),
        }
    }
}

fn try_charge(
    category: &Arc<Category>,
    name: &str,
    bytes: u64,
) -> Result<BudgetCharge, OverBudget> {
    let limit = category.limit.load(Ordering::Acquire);
    let mut current = category.current.load(Ordering::Acquire);
    loop {
        let next = current.saturating_add(bytes);
        if limit != 0 && next > limit {
            category.refusals.fetch_add(1, Ordering::AcqRel);
            return Err(OverBudget {
                category: name.to_owned(),
                requested: bytes,
                current,
                limit,
            });
        }
        match category.current.compare_exchange_weak(
            current,
            next,
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(_) => {
                category.peak.fetch_max(next, Ordering::AcqRel);
                return Ok(BudgetCharge {
                    category: category.clone(),
                    bytes,
                });
            }
            Err(actual) => current = actual,
        }
    }
}

/// One category of a [`MemoryBudget`] (see
/// [`MemoryBudget::category_handle`]).
#[derive(Clone)]
pub struct BudgetCategory {
    name: String,
    category: Arc<Category>,
}

impl fmt::Debug for BudgetCategory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "BudgetCategory({})", self.name)
    }
}

impl BudgetCategory {
    /// Charges `bytes` if they fit under the limit.
    pub fn try_charge(&self, bytes: u64) -> Result<BudgetCharge, OverBudget> {
        try_charge(&self.category, &self.name, bytes)
    }

    /// Charges `bytes` even over the limit.
    pub fn charge(&self, bytes: u64) -> BudgetCharge {
        self.category.add(bytes);
        BudgetCharge {
            category: self.category.clone(),
            bytes,
        }
    }

    pub fn current(&self) -> u64 {
        self.category.current.load(Ordering::Acquire)
    }
}

/// Bytes charged to a budget category, given back on drop.
pub struct BudgetCharge {
    category: Arc<Category>,
    bytes: u64,
}

impl fmt::Debug for BudgetCharge {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "BudgetCharge({} bytes)", self.bytes)
    }
}

impl BudgetCharge {
    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    /// Changes the charged amount (a buffer grew or shrank); growth past the
    /// limit counts as an overrun.
    pub fn resize(&mut self, bytes: u64) {
        if bytes > self.bytes {
            self.category.add(bytes - self.bytes);
        } else {
            self.category.sub(self.bytes - bytes);
        }
        self.bytes = bytes;
    }
}

impl Drop for BudgetCharge {
    fn drop(&mut self) {
        self.category.sub(self.bytes);
    }
}
