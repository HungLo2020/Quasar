//! Rectangles of different sizes, packed into a larger one.
use std::{cmp::Reverse, fmt};

/// How [`pack`] may place what it gets.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PackOptions {
    /// The most that the whole may be wide and high. What graphics cards can
    /// do differs: 8192 works nearly everywhere.
    pub max: (u32, u32),
    /// Free pixels on all four sides of each rectangle, so 2 rectangles are
    /// at least twice as far apart. Repeat the edge of a picture there, and
    /// filtering doesn't mix it with its neighbors.
    pub padding: u32,
    /// Places, and the size of the whole, are multiples of this. With
    /// `1 << n`, pictures don't share a pixel in the first `n` smaller copies
    /// (mip levels) of the whole.
    pub align: u32,
}
impl Default for PackOptions {
    fn default() -> Self {
        Self {
            max: (8192, 8192),
            padding: 0,
            align: 1,
        }
    }
}

/// Where [`pack`] put each rectangle.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Packed {
    /// Size of the whole. A texture may be larger, for example the next power
    /// of two.
    pub size: (u32, u32),
    /// The top left corner of each rectangle without its padding, in the
    /// order they were given.
    pub places: Vec<(u32, u32)>,
}

/// Why there is no [`Packed`]. The numbers count the sizes given to [`pack`]
/// from 0.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum PackError {
    /// These are larger than [`PackOptions::max`] on their own.
    TooLarge(Vec<usize>),
    /// Each would fit alone, but after the others there was no room for these.
    NoRoom(Vec<usize>),
}
impl fmt::Display for PackError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (which, why) = match self {
            Self::TooLarge(which) => (which, "larger than the most the whole may be"),
            Self::NoRoom(which) => (which, "left without room"),
        };
        write!(
            f,
            "{} rectangles are {why}, the first is number ",
            which.len()
        )?;
        write!(f, "{}", which.first().copied().unwrap_or_default())
    }
}
impl std::error::Error for PackError {}

/// Finds a place for rectangles of all these `sizes` in one as small as it
/// can: all of them, or an error that says which ones are the trouble. The same
/// sizes and options always give the same places.
///
/// What has no width or no height takes no room and gets the place (0, 0).
///
/// It doesn't try every order, so what fills `max` to the last pixels can be
/// refused although there would be a way. To add rectangles later, or to go on
/// in a second texture, use a [`Packer`].
///
/// ```
/// use quasar_pictures::{PackOptions, pack};
///
/// let options = PackOptions { padding: 1, ..Default::default() };
/// let sheet = pack(&[(16, 16), (48, 20), (8, 32)], &options)?;
/// let (x, y) = sheet.places[1];
/// println!("the second of them is at {x}, {y} of a texture of {:?}", sheet.size);
/// # Ok::<(), quasar_pictures::PackError>(())
/// ```
pub fn pack(sizes: &[(u32, u32)], options: &PackOptions) -> Result<Packed, PackError> {
    let align = options.align.max(1);
    let max = (options.max.0 / align * align, options.max.1 / align * align);
    // Each gets a cell with its padding, in multiples of `align`, so that
    // everything in a row of cells is aligned too.
    let before = u64::from(options.padding).next_multiple_of(align.into());
    let after = u64::from(options.padding) + before;
    let side = |length: u32, max: u32| {
        let side = (u64::from(length) + after).next_multiple_of(align.into());
        u32::try_from(side).ok().filter(|side| *side <= max)
    };
    let mut cells = Vec::with_capacity(sizes.len());
    let mut too_large = Vec::new();
    for (index, &(width, height)) in sizes.iter().enumerate() {
        if width == 0 || height == 0 {
            continue;
        }
        match (side(width, max.0), side(height, max.1)) {
            (Some(width), Some(height)) => cells.push((index, width, height)),
            _ => too_large.push(index),
        }
    }
    if !too_large.is_empty() {
        return Err(PackError::TooLarge(too_large));
    }
    // High ones first: then the next ones fill up even rows.
    cells.sort_by_key(|&(index, width, height)| (Reverse((height, width)), index));

    // The widths to try: from a square to half as wide again, and all there
    // is if that is too high.
    let area: u128 = cells
        .iter()
        .map(|c| u128::from(c.1) * u128::from(c.2))
        .sum();
    let widest = cells.iter().map(|cell| cell.1).max().unwrap_or(0);
    let square = u32::try_from(area.isqrt()).unwrap_or(u32::MAX);
    let mut widths: Vec<u32> = (16..=24)
        .map(|part| u64::from(square) * part / 16)
        .map(|width| width.next_multiple_of(align.into()).min(max.0.into()) as u32)
        .map(|width| width.max(widest))
        .chain([max.0])
        .collect();
    widths.dedup();
    let mut best: Option<Layout> = None;
    let mut left = Vec::new();
    for width in widths {
        if best.is_some() && width == max.0 {
            break;
        }
        match place(&cells, width, max.1) {
            Ok(layout) if best.as_ref().is_none_or(|best| layout.cost() < best.cost()) => {
                best = Some(layout);
            }
            Ok(_) => {}
            Err(without) => left = without,
        }
    }
    let Some(best) = best else {
        left.sort_unstable();
        return Err(PackError::NoRoom(left));
    };
    let mut places = vec![(0, 0); sizes.len()];
    for (&(index, ..), (x, y)) in cells.iter().zip(best.places) {
        places[index] = (x + before as u32, y + before as u32);
    }
    Ok(Packed {
        size: best.size,
        places,
    })
}

/// The places of all cells, and how much of the whole they use.
struct Layout {
    size: (u32, u32),
    places: Vec<(u32, u32)>,
}
impl Layout {
    /// The smaller the better, and a square is better than a strip.
    fn cost(&self) -> (u64, u32) {
        let (width, height) = self.size;
        (u64::from(width) * u64::from(height), width.max(height))
    }
}

/// Places the cells, or says which ones found no room.
fn place(cells: &[(usize, u32, u32)], width: u32, height: u32) -> Result<Layout, Vec<usize>> {
    let mut packer = Packer::new(width, height);
    let mut places = Vec::with_capacity(cells.len());
    let mut left = Vec::new();
    for &(index, width, height) in cells {
        match packer.insert(width, height) {
            Some(place) => places.push(place),
            None => left.push(index),
        }
    }
    if left.is_empty() {
        let size = packer.used();
        Ok(Layout { size, places })
    } else {
        Err(left)
    }
}

/// Places rectangles in one of a fixed size, one after the other as they come.
/// What has a place keeps it. [`pack`] is better if you have them all.
///
/// ```
/// use quasar_pictures::Packer;
///
/// let mut page = Packer::new(64, 64);
/// assert_eq!(page.insert(40, 30), Some((0, 0)));
/// assert_eq!(page.insert(24, 10), Some((40, 0)));
/// // No room is left for this one: start another page.
/// assert_eq!(page.insert(64, 50), None);
/// ```
#[derive(Clone, Debug)]
pub struct Packer {
    size: (u32, u32),
    used: (u32, u32),
    /// The lower edge of what is taken, from left to right, without gaps.
    /// Whatever is below it is free.
    edge: Vec<Step>,
}
#[derive(Clone, Copy, Debug)]
struct Step {
    x: u32,
    y: u32,
    width: u32,
}
impl Packer {
    pub fn new(width: u32, height: u32) -> Self {
        let edge = vec![Step { x: 0, y: 0, width }];
        Self {
            size: (width, height),
            used: (0, 0),
            edge,
        }
    }

    /// The size of the whole.
    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    /// How much of the whole, from the top left corner, has been used so far.
    pub fn used(&self) -> (u32, u32) {
        self.used
    }

    /// The top left corner of a free place for a rectangle of this size, which
    /// is taken from now on. `None` if there is none, which changes nothing.
    /// What has no width or no height takes no room.
    pub fn insert(&mut self, width: u32, height: u32) -> Option<(u32, u32)> {
        if width > self.size.0 || height > self.size.1 {
            return None;
        }
        if width == 0 || height == 0 {
            return Some((0, 0));
        }
        // As high up as it goes, and then where the least is lost above it.
        let (_, _, first, y) = (0..self.edge.len())
            .filter_map(|first| {
                let (y, lost) = self.fits(first, width, height)?;
                Some((y, lost, first, y))
            })
            .min()?;
        let x = self.edge[first].x;
        // It hides the steps above it, the last one maybe only in part.
        let end = x + width;
        let mut last = first;
        while last < self.edge.len() && self.edge[last].x + self.edge[last].width <= end {
            last += 1;
        }
        if let Some(step) = self.edge.get_mut(last)
            && step.x < end
        {
            step.width -= end - step.x;
            step.x = end;
        }
        let step = Step {
            x,
            y: y + height,
            width,
        };
        self.edge.splice(first..last, [step]);
        // Steps of the same height are one.
        if self
            .edge
            .get(first + 1)
            .is_some_and(|next| next.y == step.y)
        {
            self.edge[first].width += self.edge.remove(first + 1).width;
        }
        if first > 0 && self.edge[first - 1].y == step.y {
            self.edge[first - 1].width += self.edge.remove(first).width;
        }
        self.used = (self.used.0.max(end), self.used.1.max(step.y));
        Some((x, y))
    }

    /// How far down a rectangle has to go that starts at the step `first`, and
    /// how many pixels are lost above it. `None` if it is too large there.
    fn fits(&self, first: usize, width: u32, height: u32) -> Option<(u32, u64)> {
        let end = self.edge[first].x.checked_add(width)?;
        if end > self.size.0 {
            return None;
        }
        let steps = || self.edge[first..].iter().take_while(|step| step.x < end);
        let y = steps().map(|step| step.y).max()?;
        if y > self.size.1 - height {
            return None;
        }
        let lost = |step: &Step| {
            let width = step.width.min(end - step.x);
            u64::from(y - step.y) * u64::from(width)
        };
        Some((y, steps().map(lost).sum()))
    }
}
