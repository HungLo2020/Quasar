//! Outlines on a grid: making them straight, and filling them with triangles.

/// A corner of a column.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Corner {
    pub at: (i32, i32),
    pub height: f32,
}

type At = (i32, i32);

/// Twice the area to the left of the line from `a` over `b` to `c`.
fn left(a: At, b: At, c: At) -> i64 {
    let by = |v: i32, from: i32| i64::from(v) - i64::from(from);
    by(b.0, a.0) * by(c.1, a.1) - by(c.0, a.0) * by(b.1, a.1)
}

fn far(a: At, b: At) -> i64 {
    let by = |v: i32, from: i32| (i64::from(v) - i64::from(from)).pow(2);
    by(a.0, b.0) + by(a.1, b.1)
}

/// How much higher `c` is than the line from `a` to `b` beside it. None for
/// one that is not beside it.
fn above(a: Corner, b: Corner, c: Corner) -> Option<f32> {
    let by = |v: At| (i64::from(v.0 - a.at.0), i64::from(v.1 - a.at.1));
    let ((x, z), (cx, cz)) = (by(b.at), by(c.at));
    let along = cx * x + cz * z;
    let length = far(a.at, b.at);
    (0..=length).contains(&along).then(|| {
        let part = along as f32 / length.max(1) as f32;
        c.height - (a.height + (b.height - a.height) * part)
    })
}

/// How far a line may cut across one or two corners of a wall. A longer one
/// has to take the place of more, or walls along the grid would end askew.
const SHORT: i64 = 4;

/// Leaves out corners of a wall. What lies to the left of it still does, and
/// no more than a column to the right of the new line is left out. If not
/// `straight`, only those go that are on a line.
pub(super) fn straight_wall(wall: &[Corner], slack: f32, straight: bool) -> Vec<Corner> {
    let mut line = vec![wall[0]];
    let mut from = 0;
    while from + 1 < wall.len() {
        let fits = |to: usize| {
            let (a, b) = (wall[from], wall[to]);
            let length = far(a.at, b.at);
            let turns = wall[from..=to]
                .windows(3)
                .filter(|c| left(c[0].at, c[1].at, c[2].at) != 0);
            let short = length <= SHORT * SHORT;
            if !short && (1..3).contains(&turns.count()) {
                return false;
            }
            wall[from + 1..to].iter().all(|c| {
                let area = left(a.at, b.at, c.at);
                let near = if straight {
                    area <= 0 && area * area <= length
                } else {
                    area == 0
                };
                near && above(a, b, *c).is_some_and(|h| h.abs() <= slack)
            })
        };
        let most = wall.len().min(from + 4 * super::map::TILE as usize);
        let to = (from + 2..most).rev().find(|to| fits(*to));
        from = to.unwrap_or(from + 1);
        line.push(wall[from]);
    }
    // Two of different heights in one place, where it went around a slit.
    // The ends stay, as others may have them too.
    let mut i = 1;
    while i + 1 < line.len() {
        if line[i].at == line[i - 1].at || line[i].at == line[i + 1].at {
            line.remove(i);
        } else {
            i += 1;
        }
    }
    line
}

/// Leaves out the corners of a border that lie on a line. The outcome is the
/// same from both sides of it.
pub(super) fn straight_border(border: &[Corner], slack: f32) -> Vec<Corner> {
    let key = |c: &Corner| (c.at, c.height.to_bits());
    let (first, last) = (&border[0], &border[border.len() - 1]);
    if key(last) < key(first) {
        let back: Vec<Corner> = border.iter().rev().copied().collect();
        let mut line = straight_border(&back, slack);
        line.reverse();
        return line;
    }
    let mut keep = vec![false; border.len()];
    (keep[0], keep[border.len() - 1]) = (true, true);
    let mut open = vec![(0, border.len() - 1)];
    while let Some((from, to)) = open.pop() {
        let (a, b) = (border[from], border[to]);
        let off = |c: Corner| match above(a, b, c) {
            Some(h) if left(a.at, b.at, c.at) == 0 => (h.abs() - slack).max(0.0),
            // Any corner next to the line is worse than any height.
            _ => 1e6 + far(a.at, c.at).min(far(b.at, c.at)) as f32,
        };
        let worst = (from + 1..to).max_by(|i, j| off(border[*i]).total_cmp(&off(border[*j])));
        if let Some(worst) = worst.filter(|i| off(border[*i]) > 0.0) {
            keep[worst] = true;
            open.extend([(from, worst), (worst, to)]);
        }
    }
    let kept = border.iter().zip(keep).filter(|(_, keep)| *keep);
    kept.map(|(corner, _)| *corner).collect()
}

/// Whether `c` is on the line from `a` to `b`.
fn between(a: At, b: At, c: At) -> bool {
    left(a, b, c) == 0
        && (a.0.min(b.0)..=a.0.max(b.0)).contains(&c.0)
        && (a.1.min(b.1)..=a.1.max(b.1)).contains(&c.1)
}

fn cross(a: At, b: At, c: At, d: At) -> bool {
    let apart = |a, b, c, d| (left(a, b, c) > 0) != (left(a, b, d) > 0);
    let on = [(a, b, c), (a, b, d), (c, d, a), (c, d, b)];
    if on.iter().any(|(a, b, c)| left(*a, *b, *c) == 0) {
        return on.iter().any(|(a, b, c)| between(*a, *b, *c));
    }
    apart(a, b, c, d) && apart(c, d, a, b)
}

/// Whether the line from corner `i` to `to` sets out inside of an outline
/// with the inside to its left.
fn inward(line: &[Corner], i: usize, to: At) -> bool {
    let at = line[i].at;
    let next = line[(i + 1) % line.len()].at;
    let last = line[(i + line.len() - 1) % line.len()].at;
    if left(last, at, next) >= 0 {
        left(at, to, last) > 0 && left(to, at, next) > 0
    } else {
        !(left(at, to, next) >= 0 && left(to, at, last) >= 0)
    }
}

/// Whether nothing of an outline is on the line between two places.
fn clear(line: &[Corner], a: At, b: At) -> bool {
    (0..line.len()).all(|i| {
        let (c, d) = (line[i].at, line[(i + 1) % line.len()].at);
        let ends = [c, d].iter().any(|v| *v == a || *v == b);
        if ends {
            // It may start where this ends, but not run along it.
            let on = |v: At| v != a && v != b && between(a, b, v);
            !on(c) && !on(d)
        } else {
            !cross(a, b, c, d)
        }
    })
}

/// Twice the area inside of an outline.
fn area(line: &[Corner]) -> i64 {
    let next = line.iter().cycle().skip(1);
    let pairs = line.iter().zip(next);
    pairs.map(|(a, b)| left((0, 0), a.at, b.at)).sum()
}

/// Fills one outline, with the inside to its left, without the holes in it,
/// which go the other way around. None if they cross.
pub(super) fn fill(outlines: &[Vec<Corner>]) -> Option<Vec<[Corner; 3]>> {
    let whole: i64 = outlines.iter().map(|o| area(o)).sum();
    let (mut holes, outer): (Vec<_>, Vec<_>) = outlines.iter().partition(|o| area(o) <= 0);
    let [outer] = outer[..] else {
        return None;
    };
    let mut line = outer.clone();
    // A slit is an edge in the middle of a slope that is just too high to
    // step over. Agents have no room next to a longer one.
    holes.retain(|hole| area(hole) != 0);
    holes.sort_by_key(|hole| hole.iter().map(|c| c.at).min());
    while !holes.is_empty() {
        // The shortest way from a hole to the outline makes it a part of it.
        let mut best: Option<(i64, usize, usize, usize)> = None;
        for (h, hole) in holes.iter().enumerate() {
            for (i, from) in line.iter().enumerate() {
                for (j, to) in hole.iter().enumerate() {
                    let long = far(from.at, to.at);
                    if best.is_none_or(|(least, ..)| long < least)
                        && inward(&line, i, to.at)
                        && inward(hole, j, from.at)
                        && clear(&line, from.at, to.at)
                        && holes.iter().all(|hole| clear(hole, from.at, to.at))
                    {
                        best = Some((long, h, i, j));
                    }
                }
            }
        }
        let (_, h, i, j) = best?;
        let hole = holes.remove(h);
        let around = (0..=hole.len()).map(|k| hole[(j + k) % hole.len()]);
        let more: Vec<_> = around.chain([line[i]]).collect();
        line.splice(i + 1..i + 1, more);
    }
    let mut triangles = Vec::with_capacity(line.len());
    while line.len() > 3 {
        // The ear with the shortest side cut off.
        let count = line.len();
        let ears = (0..count).filter_map(|i| {
            let (last, next) = ((i + count - 1) % count, (i + 1) % count);
            let (a, b, c) = (line[last].at, line[i].at, line[next].at);
            (left(a, b, c) > 0 && inward(&line, last, c) && clear(&line, a, c))
                .then(|| (far(a, c), i))
        });
        // One without any surface: the outline goes there and back again.
        let flat = |i: &usize| {
            let (last, next) = ((i + count - 1) % count, (i + 1) % count);
            left(line[last].at, line[*i].at, line[next].at) == 0
        };
        let ear = ears.min().map(|(_, i)| i);
        let i = ear.or_else(|| (0..count).find(flat))?;
        let (last, next) = ((i + count - 1) % count, (i + 1) % count);
        triangles.push([line[last], line[i], line[next]]);
        line.remove(i);
    }
    triangles.push([line[0], *line.get(1)?, *line.get(2)?]);
    triangles.retain(|[a, b, c]| left(a.at, b.at, c.at) != 0);
    let filled: i64 = triangles
        .iter()
        .map(|[a, b, c]| left(a.at, b.at, c.at))
        .sum();
    (filled == whole).then_some(triangles)
}
