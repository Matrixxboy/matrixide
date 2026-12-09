//! Edit types, operation log entries, span rebasing, and core errors.

use std::ops::Range;

use thiserror::Error;

use crate::actor::{Actor, CheckpointId, OpId, Revision};
use crate::selection::SelectionSet;

/// Errors returned by `openide-core` edit and history operations.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum CoreError {
    /// Edit range exceeds the buffer length or has `start > end`.
    #[error("edit range {start}..{end} is out of bounds for buffer length {len}")]
    OutOfBounds {
        /// Requested start char index.
        start: usize,
        /// Requested end char index.
        end: usize,
        /// Current buffer char length.
        len: usize,
    },
    /// A single `EditRequest` contained overlapping ranges.
    #[error("edit batch contains overlapping ranges")]
    OverlappingEdits,
    /// An edit anchored to an older revision overlapped with intervening edits.
    #[error(
        "edit conflict: base revision {base_revision:?} overlaps changes up to {current_revision:?}"
    )]
    EditConflict {
        /// Revision the edit was originally anchored against.
        base_revision: Revision,
        /// Current buffer revision.
        current_revision: Revision,
    },
    /// Requested checkpoint ID does not exist in this buffer.
    #[error("checkpoint {0:?} not found")]
    CheckpointNotFound(CheckpointId),
    /// Configuration file read or TOML parse failure.
    #[error("configuration error: {0}")]
    Config(String),
}

/// A single char-indexed replacement in a buffer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextEdit {
    /// Char range `start..end` in the target revision.
    pub range: Range<usize>,
    /// Replacement text (`""` for pure deletion).
    pub text: String,
}

impl TextEdit {
    /// Creates an insertion at char offset `pos`.
    #[must_use]
    pub fn insert(pos: usize, text: impl Into<String>) -> Self {
        Self {
            range: pos..pos,
            text: text.into(),
        }
    }

    /// Creates a deletion of char range `range`.
    #[must_use]
    pub const fn delete(range: Range<usize>) -> Self {
        Self {
            range,
            text: String::new(),
        }
    }

    /// Creates a replacement of char range `range` with `text`.
    #[must_use]
    pub fn replace(range: Range<usize>, text: impl Into<String>) -> Self {
        Self {
            range,
            text: text.into(),
        }
    }

    /// Returns `true` when this edit inserts without deleting.
    #[must_use]
    pub const fn is_insert(&self) -> bool {
        self.range.start == self.range.end
    }

    /// Returns the net char-length delta (`inserted - deleted`).
    #[must_use]
    pub fn delta(&self) -> isize {
        let inserted = self.text.chars().count() as isize;
        let deleted = (self.range.end - self.range.start) as isize;
        inserted - deleted
    }
}

/// Request submitted through the single `Buffer::apply_edit` path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditRequest {
    /// Actor performing the edit.
    pub actor: Actor,
    /// Revision the `edits` coordinates are anchored to, or `None` for the current revision.
    pub base_revision: Option<Revision>,
    /// One or more non-overlapping edits applied atomically as one undo group.
    pub edits: Vec<TextEdit>,
    /// Optional explicit selection state to install after the edit succeeds.
    pub next_selections: Option<SelectionSet>,
    /// Optional human-readable summary for audit/history UI.
    pub description: Option<String>,
}

impl EditRequest {
    /// Creates a request targeting the current buffer revision.
    #[must_use]
    pub fn new(actor: Actor, edits: Vec<TextEdit>) -> Self {
        Self {
            actor,
            base_revision: None,
            edits,
            next_selections: None,
            description: None,
        }
    }

    /// Anchors this request to an explicit `base_revision` for conflict-checked rebasing.
    #[must_use]
    pub const fn with_base_revision(mut self, revision: Revision) -> Self {
        self.base_revision = Some(revision);
        self
    }

    /// Sets explicit post-edit selections.
    #[must_use]
    pub fn with_next_selections(mut self, selections: SelectionSet) -> Self {
        self.next_selections = Some(selections);
        self
    }

    /// Attaches a human-readable description to the edit group.
    #[must_use]
    pub fn with_description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }
}

/// Recorded operation entry in the buffer's actor-tagged op-log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditOperation {
    /// Unique operation identifier.
    pub id: OpId,
    /// Buffer revision immediately after this operation was applied.
    pub revision: Revision,
    /// Transaction group ID (shared by multi-cursor or batch edits).
    pub group_id: u64,
    /// Actor that authored this operation.
    pub actor: Actor,
    /// Exact edit applied to the rope.
    pub applied_edit: TextEdit,
    /// Exact inverse edit needed to undo `applied_edit`.
    pub inverse_edit: TextEdit,
}

/// Summary returned when an [`EditRequest`] is applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditReceipt {
    /// Revision before the request ran.
    pub before_revision: Revision,
    /// Revision after the request ran (same as `before_revision` if no-op).
    pub after_revision: Revision,
    /// Whether any buffer characters were actually modified.
    pub changed: bool,
    /// Operation group ID if `changed` is `true`.
    pub group_id: Option<u64>,
}

/// Transforms `edit` across an intervening operation `intervening` (OT span rebase).
pub(crate) fn rebase_edit_over(
    edit: &TextEdit,
    intervening: &TextEdit,
    base_revision: Revision,
    current_revision: Revision,
) -> Result<TextEdit, CoreError> {
    let e_start = edit.range.start;
    let e_end = edit.range.end;
    let p_start = intervening.range.start;
    let p_end = intervening.range.end;

    // Two concurrent pure insertions at the exact same offset are flagged as a conflict
    // so an agent or external client cannot silently splice inside concurrent typing.
    if e_start == e_end && p_start == p_end && e_start == p_start {
        return Err(CoreError::EditConflict {
            base_revision,
            current_revision,
        });
    }

    if e_end <= p_start {
        return Ok(edit.clone());
    }

    if e_start >= p_end {
        let delta = intervening.delta();
        let new_start = (e_start as isize + delta).max(0) as usize;
        let new_end = (e_end as isize + delta).max(0) as usize;
        return Ok(TextEdit {
            range: new_start..new_end,
            text: edit.text.clone(),
        });
    }

    Err(CoreError::EditConflict {
        base_revision,
        current_revision,
    })
}

#[cfg(test)]
mod tests {
    use super::{CoreError, TextEdit, rebase_edit_over};
    use crate::actor::Revision;

    #[test]
    fn rebase_shifts_edit_after_intervening_insert() {
        let edit = TextEdit::insert(10, "agent");
        let intervening = TextEdit::insert(2, "xyz");
        let rebased = rebase_edit_over(&edit, &intervening, Revision(1), Revision(2));
        assert_eq!(rebased, Ok(TextEdit::insert(13, "agent")));
    }

    #[test]
    fn rebase_rejects_overlapping_edit() {
        let edit = TextEdit::replace(4..8, "agent");
        let intervening = TextEdit::replace(6..10, "human");
        let rebased = rebase_edit_over(&edit, &intervening, Revision(1), Revision(2));
        assert_eq!(
            rebased,
            Err(CoreError::EditConflict {
                base_revision: Revision(1),
                current_revision: Revision(2),
            })
        );
    }

    #[test]
    fn rebase_rejects_same_offset_concurrent_insert() {
        let edit = TextEdit::insert(5, "a");
        let intervening = TextEdit::insert(5, "b");
        let rebased = rebase_edit_over(&edit, &intervening, Revision(1), Revision(2));
        assert_eq!(
            rebased,
            Err(CoreError::EditConflict {
                base_revision: Revision(1),
                current_revision: Revision(2),
            })
        );
    }
}
