//! Where each row starts.

/// The heights of rows. All the same costs nothing to keep; otherwise a row
/// is found, and changed, in about as many steps as the number of rows has
/// binary digits.
#[derive(Clone, Debug)]
pub(super) enum Heights {
    Same {
        height: f32,
        count: usize,
    },
    Each {
        heights: Vec<f32>,
        /// A Fenwick tree: `sums[i]` is the sum of the last
        /// `lowest_bit(i + 1)` heights up to row `i`.
        sums: Vec<f64>,
    },
}

fn sound(height: f32) -> f32 {
    if height.is_finite() {
        height.max(1.0)
    } else {
        1.0
    }
}

fn lowest_bit(i: usize) -> usize {
    i & i.wrapping_neg()
}

impl Heights {
    pub fn new(height: f32) -> Self {
        Self::Same {
            height: sound(height),
            count: 0,
        }
    }

    pub fn set_count(&mut self, rows: usize) {
        if let Self::Same { count, .. } = self {
            *count = rows;
        }
    }

    pub fn set_all(&mut self, heights: impl Iterator<Item = f32>) {
        let heights: Vec<f32> = heights.map(sound).collect();
        let mut sums: Vec<f64> = heights.iter().map(|height| f64::from(*height)).collect();
        for i in 1..=sums.len() {
            let above = i + lowest_bit(i);
            if above <= sums.len() {
                sums[above - 1] += sums[i - 1];
            }
        }
        *self = Self::Each { heights, sums };
    }

    pub fn set(&mut self, row: usize, height: f32) {
        let Self::Each { heights, sums } = self else {
            return;
        };
        let Some(old) = heights.get_mut(row) else {
            return;
        };
        let more = f64::from(sound(height)) - f64::from(*old);
        *old = sound(height);
        let mut i = row + 1;
        while i <= sums.len() {
            sums[i - 1] += more;
            i += lowest_bit(i);
        }
    }

    pub fn height(&self, row: usize) -> f32 {
        match self {
            Self::Same { height, .. } => *height,
            Self::Each { heights, .. } => heights.get(row).copied().unwrap_or(1.0),
        }
    }

    /// Where `row` starts, or all rows end.
    pub fn top(&self, row: usize) -> f64 {
        match self {
            Self::Same { height, count } => row.min(*count) as f64 * f64::from(*height),
            Self::Each { sums, .. } => {
                let mut i = row.min(sums.len());
                let mut top = 0.0;
                while i > 0 {
                    top += sums[i - 1];
                    i -= lowest_bit(i);
                }
                top
            }
        }
    }

    pub fn total(&self) -> f64 {
        self.top(usize::MAX)
    }

    /// The row at `y`; past the end it is the number of rows.
    pub fn row_at(&self, y: f64) -> usize {
        match self {
            Self::Same { height, count } => {
                ((y / f64::from(*height)).floor().max(0.0) as usize).min(*count)
            }
            Self::Each { sums, .. } => {
                let mut row = 0;
                let mut left = y.max(0.0);
                let mut step = sums.len().checked_ilog2().map_or(0, |bits| 1 << bits);
                while step > 0 {
                    if row + step <= sums.len() && sums[row + step - 1] <= left {
                        row += step;
                        left -= sums[row - 1];
                    }
                    step /= 2;
                }
                row
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_of_different_heights_are_found() {
        for count in [0_usize, 1, 2, 7, 8, 100] {
            let list: Vec<f32> = (0..count).map(|i| 10.0 + (i * 7 % 13) as f32).collect();
            let mut heights = Heights::new(1.0);
            heights.set_all(list.iter().copied());
            if count > 5 {
                heights.set(5, 99.0);
            }
            let mut top = 0.0;
            for row in 0..count {
                let height = heights.height(row);
                assert_eq!(heights.top(row), top);
                assert_eq!(heights.row_at(top), row);
                assert_eq!(heights.row_at(top + f64::from(height) - 0.01), row);
                top += f64::from(height);
            }
            assert_eq!((heights.total(), heights.row_at(top)), (top, count));
        }
    }
}
