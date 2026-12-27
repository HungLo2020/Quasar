//! Draws that keep the game's order, with what each step drew, so that the
//! next list can take over what stays.
use crate::batch::{Patch, Runs, triangles};
use quasar_voxel_view::DrawRecord;
use std::ops::Range;

/// What one step of a pass drew.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Drawn {
    /// How many draws there are up to its last.
    end: u32,
    records: u32,
    /// Its first record is part of a draw of an earlier step.
    continues: bool,
}

/// What each step drew.
#[derive(Default)]
pub(crate) struct Steps {
    drawn: Vec<Drawn>,
    /// The step that isn't at its end yet.
    open: Drawn,
    /// Arguments that are not where they were in the list before.
    changed: Vec<Range<usize>>,
}

impl Steps {
    /// Counts a record. It `joined` a draw that was there, or it is the last of
    /// `draws`.
    #[inline]
    pub fn add(&mut self, joined: bool, draws: usize) {
        let before = self.drawn.last().map_or(0, |step| step.end);
        self.open.continues |= joined && draws as u32 == before;
        self.open.records += 1;
    }

    pub fn end_step(&mut self, draws: usize) {
        self.open.end = draws as u32;
        self.drawn.push(std::mem::take(&mut self.open));
    }

    pub fn take_changed(&mut self) -> Vec<Range<usize>> {
        std::mem::take(&mut self.changed)
    }

    fn has_changed(&mut self, args: Range<usize>) {
        match self.changed.last_mut() {
            Some(last) if last.end >= args.start => last.end = last.end.max(args.end),
            _ if args.is_empty() => {}
            _ => self.changed.push(args),
        }
    }

    /// The draws of a step.
    fn draws(&self, step: usize) -> Range<usize> {
        let start = step
            .checked_sub(1)
            .map_or(0, |before| self.drawn[before].end);
        start as usize..self.drawn[step].end as usize
    }
}

/// Lists a pass again. Stretches of steps that stay are copied from the list
/// before.
pub(crate) struct InOrder<'a, P> {
    to: &'a mut Runs<P>,
    old: Runs<P>,
    was: Steps,
    new: Runs<P>,
    /// The first of the old runs that was not copied to its end.
    run: usize,
    /// Copied up to this one of the old draws.
    copied: usize,
    /// No new step came since.
    is_last: bool,
    /// Draws at the start of a new step.
    from: usize,
    added: usize,
}

impl<'a, P: Copy + PartialEq> InOrder<'a, P> {
    /// `None` when `runs` doesn't know its steps.
    pub fn new(runs: &'a mut Runs<P>) -> Option<Self> {
        let was = runs.steps.take()?;
        let old = std::mem::take(runs);
        let mut new = Runs::default();
        new.culls = old.culls;
        new.keep_order();
        new.reserve(old.args().len(), old.runs.len());
        Some(Self {
            to: runs,
            old,
            was,
            new,
            run: 0,
            copied: 0,
            is_last: true,
            from: 0,
            added: 0,
        })
    }

    fn steps(&mut self) -> &mut Steps {
        self.new.steps.as_mut().expect("set at the start")
    }
}

impl<P: Copy + PartialEq> Patch<P> for InOrder<'_, P> {
    fn keep(&mut self, steps: Range<usize>) -> Option<()> {
        if steps.is_empty() {
            return Some(());
        }
        let first = self.was.draws(steps.start).start;
        if self.was.drawn[steps.start].continues && !(self.is_last && self.copied == first) {
            return None;
        }
        let draws = first..self.was.draws(steps.end - 1).end;
        let at = self.new.args().len();
        if at != first {
            self.steps().has_changed(at..at + draws.len());
        }
        // The runs that these draws are part of.
        while self.old.runs[self.run..]
            .first()
            .is_some_and(|run| run.draws.end <= draws.start)
        {
            self.run += 1;
        }
        while let Some(run) = self.old.runs.get(self.run)
            && run.draws.start < draws.end
        {
            let part = run.draws.start.max(draws.start)..run.draws.end.min(draws.end);
            let args = &self.old.args()[part.clone()];
            let triangles = match part == run.draws {
                true => run.triangles,
                false => args.iter().map(triangles).sum(),
            };
            self.new.append(run, args, triangles);
            if run.draws.end > draws.end {
                break;
            }
            self.run += 1;
        }
        let (mut records, start) = (0, at as u32);
        let new = self.new.steps.as_mut().expect("set at the start");
        new.drawn.extend(self.was.drawn[steps].iter().map(|step| {
            records += step.records as usize;
            Drawn {
                end: step.end - first as u32 + start,
                ..*step
            }
        }));
        self.new.joined += records - draws.len();
        self.copied = draws.end;
        self.is_last = true;
        Some(())
    }

    fn free(&mut self, step: usize) -> Option<()> {
        // A draw that was copied may have records of this step.
        let has_part = self.was.drawn[step].continues && self.copied == self.was.draws(step).start;
        (!has_part).then_some(())
    }

    fn start_step(&mut self) {
        self.from = self.new.args().len();
        self.is_last = false;
    }

    #[inline]
    fn put(&mut self, _: u32, program: P, r: &DrawRecord) -> Option<()> {
        self.new.push(program, r);
        Some(())
    }

    fn end_step(&mut self) {
        let end = self.new.args().len();
        self.added += end - self.from;
        self.new.end_step();
        // The first record may have made the draw before it larger.
        if self
            .steps()
            .drawn
            .last()
            .is_some_and(|step| step.records > 0)
        {
            let from = self.from.saturating_sub(1);
            self.steps().has_changed(from..end);
        }
    }

    fn finish(mut self) -> usize {
        self.new.stays_in(&mut self.old);
        *self.to = self.new;
        self.added
    }
}
