//! Files dragged onto the window from another program.
use crate::{FrameInput, InputState};
use std::path::PathBuf;

/// Files let go over the window in one drag.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FileDrop {
    pub paths: Vec<PathBuf>,
    /// Where they were let go, in physical pixels like
    /// [`InputState::cursor_physical`]; `None` where the system does not say.
    pub position: Option<(f64, f64)>,
}

/// What an input state or frame knows of files being dragged.
#[derive(Clone, Debug, Default)]
pub(crate) struct DraggedFiles {
    /// Files held over the window now.
    hovered: Vec<PathBuf>,
    /// Drops since the edges were last consumed.
    dropped: Vec<FileDrop>,
    /// The next dropped file belongs to the last drop.
    same_drop: bool,
}

impl DraggedFiles {
    pub fn clear(&mut self) {
        self.hovered.clear();
        self.clear_dropped();
    }

    pub fn clear_dropped(&mut self) {
        self.dropped.clear();
        self.same_drop = false;
    }

    pub fn has_dropped(&self) -> bool {
        !self.dropped.is_empty()
    }

    /// Puts an earlier frame's drops ahead of these.
    pub fn prepend_dropped(&mut self, earlier: &Self) {
        self.dropped.splice(0..0, earlier.dropped.iter().cloned());
    }

    /// Another source's hovered files count while this one has none.
    pub fn merge_hovered(&mut self, other: &Self) {
        if self.hovered.is_empty() {
            self.hovered.clone_from(&other.hovered);
        }
    }

    pub fn copy_from(&mut self, state: &InputState) {
        self.hovered.clone_from(&state.files.hovered);
        self.dropped.clone_from(&state.files.dropped);
    }
}

impl InputState {
    /// A file is held over the window. Call it once for each file of a drag,
    /// as the window does; a script can do the same.
    pub fn hover_file(&mut self, path: impl Into<PathBuf>) {
        self.files.same_drop = false;
        self.files.hovered.push(path.into());
    }

    /// The dragged files left the window, or the drag was called off.
    pub fn files_left(&mut self) {
        self.files.hovered.clear();
    }

    /// A file was let go at the cursor's position. Files that follow each
    /// other are one [`FileDrop`], until [`Self::hover_file`] starts another.
    pub fn drop_file(&mut self, path: impl Into<PathBuf>) {
        self.files.hovered.clear();
        if !self.files.same_drop {
            self.files.dropped.push(FileDrop {
                paths: Vec::new(),
                position: self.cursor_physical,
            });
            self.files.same_drop = true;
        }
        if let Some(drop) = self.files.dropped.last_mut() {
            drop.paths.push(path.into());
        }
    }

    /// The files held over the window now, for showing where they can go.
    pub fn hovered_files(&self) -> &[PathBuf] {
        &self.files.hovered
    }

    /// Files dropped since the edges were last consumed.
    pub fn dropped_files(&self) -> &[FileDrop] {
        &self.files.dropped
    }
}

impl FrameInput {
    /// The files held over the window in this frame. The cursor position
    /// follows the drag, so whatever is under the cursor is where they go.
    pub fn hovered_files(&self) -> &[PathBuf] {
        &self.files.hovered
    }

    /// Files dropped on the window and not taken yet.
    pub fn dropped_files(&self) -> &[FileDrop] {
        &self.files.dropped
    }

    /// Takes the dropped files, so that no later frame or consumer sees them
    /// again.
    pub fn take_dropped_files(&mut self) -> Vec<FileDrop> {
        if !self.files.has_dropped() {
            return Vec::new();
        }
        self.consumed.dropped_files = true;
        std::mem::take(&mut self.files.dropped)
    }
}
