use quasar_core::MathPolicy;

/// Minecraft's `Mth` sine table: 65,536 `float`s of `Math.sin`, indexed by
/// `(int)(radians * 10430.378F) & 65535` (cosine adds a quarter turn).
#[derive(Clone)]
pub struct MthTable {
    table: Box<[f32]>,
}

impl std::fmt::Debug for MthTable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("MthTable")
    }
}

impl Default for MthTable {
    fn default() -> Self {
        Self::new()
    }
}

impl MthTable {
    /// Builds the table (256 KiB).
    pub fn new() -> Self {
        let table = (0..65536)
            .map(|i| (f64::from(i) * std::f64::consts::PI * 2.0 / 65536.0).sin() as f32)
            .collect();
        Self { table }
    }

    /// The raw table.
    pub fn table(&self) -> &[f32] {
        &self.table
    }

    /// `Mth.sin(float)`.
    pub fn sin(&self, radians: f32) -> f32 {
        self.table[((radians * 10430.378) as i32 & 65535) as usize]
    }

    /// `Mth.cos(float)`.
    pub fn cos(&self, radians: f32) -> f32 {
        self.table[((radians * 10430.378 + 16384.0) as i32 & 65535) as usize]
    }
}

impl MathPolicy for MthTable {
    fn sin(&self, radians: f32) -> f32 {
        MthTable::sin(self, radians)
    }
    fn cos(&self, radians: f32) -> f32 {
        MthTable::cos(self, radians)
    }
}
