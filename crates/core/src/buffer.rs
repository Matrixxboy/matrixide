//! Rope-backed buffer, actor-tagged edit API, multi-cursor helpers, and undo/redo.

use std::path::{Path, PathBuf};

use ropey::Rope;

use crate::actor::{Actor, Checkpoint, CheckpointId, OpId, Revision};
use crate::edit::{CoreError, EditOperation, EditReceipt, EditRequest, TextEdit, rebase_edit_over};
use crate::selection::{Selection, SelectionSet};

/// Unique identifier for an open buffer in a workspace session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BufferId(pub u64);

#[derive(Debug, Clone)]
struct EditGroup {
    actor: Actor,
    op_indices: Vec<usize>,
    redo_edits: Vec<TextEdit>,
    selections_before: SelectionSet,
    selections_after: SelectionSet,
    undone: bool,
}

#[derive(Debug, Clone)]
struct RedoEntry {
    actor: Actor,
    edits: Vec<TextEdit>,
    selections_after: SelectionSet,
}

/// Headless text buffer backed by [`ropey::Rope`] with an actor-tagged op-log.
#[derive(Debug, Clone)]
pub struct Buffer {
    id: BufferId,
    path: Option<PathBuf>,
    rope: Rope,
    revision: Revision,
    saved_revision: Revision,
    selections: SelectionSet,
    op_log: Vec<EditOperation>,
    groups: Vec<EditGroup>,
    undo_stack: Vec<usize>,
    redo_stack: Vec<RedoEntry>,
    checkpoints: Vec<Checkpoint>,
    next_op_id: u64,
    next_group_id: u64,
    next_checkpoint_id: u64,
}

impl Buffer {
    /// Creates an empty buffer with optional file path.
    #[must_use]
    pub fn new(id: BufferId, path: Option<PathBuf>) -> Self {
        Self::from_text(id, path, "")
    }

    /// Creates a buffer initialized with `text`.
    #[must_use]
    pub fn from_text(id: BufferId, path: Option<PathBuf>, text: &str) -> Self {
        Self {
            id,
            path,
            rope: Rope::from_str(text),
            revision: Revision(0),
            saved_revision: Revision(0),
            selections: SelectionSet::single(0),
            op_log: Vec::new(),
            groups: Vec::new(),
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            checkpoints: Vec::new(),
            next_op_id: 1,
            next_group_id: 1,
            next_checkpoint_id: 1,
        }
    }

    /// Returns the buffer's unique ID.
    #[must_use]
    pub const fn id(&self) -> BufferId {
        self.id
    }

    /// Returns the associated file path, if any.
    #[must_use]
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// Updates the buffer's path and marks the current revision as saved.
    pub fn mark_saved(&mut self, path: Option<PathBuf>) {
        if path.is_some() {
            self.path = path;
        }
        self.saved_revision = self.revision;
    }

    /// Returns `true` if the buffer has unsaved edits relative to the last save.
    #[must_use]
    pub const fn is_dirty(&self) -> bool {
        self.revision.0 != self.saved_revision.0
    }

    /// Returns the current buffer revision.
    #[must_use]
    pub const fn revision(&self) -> Revision {
        self.revision
    }

    /// Returns the total number of Unicode scalar values (`char`s) in the buffer.
    #[must_use]
    pub fn len_chars(&self) -> usize {
        self.rope.len_chars()
    }

    /// Returns `true` if the buffer is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.rope.len_chars() == 0
    }

    /// Returns the number of lines in the buffer (at least 1).
    #[must_use]
    pub fn len_lines(&self) -> usize {
        self.rope.len_lines()
    }

    /// Returns the full buffer content as a [`String`].
    #[must_use]
    pub fn text(&self) -> String {
        self.rope.to_string()
    }

    /// Returns the content of `line_idx` (including trailing newline if present), or `None` if out of range.
    #[must_use]
    pub fn line(&self, line_idx: usize) -> Option<String> {
        if line_idx >= self.rope.len_lines() {
            return None;
        }
        Some(self.rope.line(line_idx).to_string())
    }

    /// Returns the content of `line_idx` without any trailing `\r\n` or `\n`.
    #[must_use]
    pub fn line_trimmed(&self, line_idx: usize) -> Option<String> {
        let mut s = self.line(line_idx)?;
        if s.ends_with('\n') {
            s.pop();
            if s.ends_with('\r') {
                s.pop();
            }
        }
        Some(s)
    }

    /// Returns `(line, col)` in 0-based char indices for `char_idx` (clamped to `len_chars()`).
    #[must_use]
    pub fn line_col(&self, char_idx: usize) -> (usize, usize) {
        let clamped = char_idx.min(self.rope.len_chars());
        let line = self.rope.char_to_line(clamped);
        let line_start = self.rope.line_to_char(line);
        (line, clamped - line_start)
    }

    /// Returns the UTF-8 byte range `start..end` (excluding trailing newline) for `line_idx`.
    #[must_use]
    pub fn line_byte_range(&self, line_idx: usize) -> Option<std::ops::Range<usize>> {
        if line_idx >= self.rope.len_lines() {
            return None;
        }
        let start = self.rope.line_to_byte(line_idx);
        let trimmed_chars = self.line_char_len_without_newline(line_idx);
        let line_char_start = self.rope.line_to_char(line_idx);
        let end = self.rope.char_to_byte(line_char_start + trimmed_chars);
        Some(start..end)
    }

    /// Converts `(line, col)` in 0-based char coordinates into a clamped char offset.
    #[must_use]
    pub fn line_col_to_char(&self, line: usize, col: usize) -> usize {
        let clamped_line = line.min(self.rope.len_lines().saturating_sub(1));
        let line_start = self.rope.line_to_char(clamped_line);
        let line_len = self.line_char_len_without_newline(clamped_line);
        line_start + col.min(line_len)
    }

    /// Returns the active [`SelectionSet`].
    #[must_use]
    pub const fn selections(&self) -> &SelectionSet {
        &self.selections
    }

    /// Replaces the active [`SelectionSet`], clamping all endpoints to `len_chars()`.
    pub fn set_selections(&mut self, mut selections: SelectionSet) {
        selections.clamp(self.rope.len_chars());
        self.selections = selections;
    }

    /// Adds a cursor at `pos` (clamped to `len_chars()`).
    pub fn add_cursor(&mut self, pos: usize) {
        self.selections.add_cursor(pos.min(self.rope.len_chars()));
    }

    /// Removes all secondary cursors/selections, keeping only the primary one.
    pub fn clear_secondary_cursors(&mut self) {
        self.selections.clear_secondary();
    }

    /// Selects the entire buffer.
    pub fn select_all(&mut self) {
        self.selections.select_all(self.rope.len_chars());
    }

    /// Returns the immutable actor-tagged operation log.
    #[must_use]
    pub fn op_log(&self) -> &[EditOperation] {
        &self.op_log
    }

    /// Returns recorded checkpoints.
    #[must_use]
    pub fn checkpoints(&self) -> &[Checkpoint] {
        &self.checkpoints
    }

    /// Creates a named checkpoint at the current buffer revision.
    pub fn create_checkpoint(&mut self, label: impl Into<String>) -> CheckpointId {
        let id = CheckpointId(self.next_checkpoint_id);
        self.next_checkpoint_id += 1;
        self.checkpoints.push(Checkpoint {
            id,
            revision: self.revision,
            label: label.into(),
        });
        id
    }

    /// Single edit path for all mutations (`Human`, `Agent`, `Extension`, `External`).
    pub fn apply_edit(&mut self, request: EditRequest) -> Result<EditReceipt, CoreError> {
        let before_revision = self.revision;
        let resolved_edits = self.resolve_request_edits(&request)?;

        if resolved_edits.is_empty() {
            if let Some(next_sel) = request.next_selections {
                self.set_selections(next_sel);
            }
            return Ok(EditReceipt {
                before_revision,
                after_revision: before_revision,
                changed: false,
                group_id: None,
            });
        }

        let selections_before = self.selections.clone();
        let group_id = self.commit_edits(request.actor, &resolved_edits)?;

        if let Some(mut next_sel) = request.next_selections {
            next_sel.clamp(self.rope.len_chars());
            self.selections = next_sel;
        } else {
            // Adjust existing selections in ascending edit order.
            let mut running_delta: isize = 0;
            for edit in &resolved_edits {
                let start = (edit.range.start as isize + running_delta).max(0) as usize;
                let old_len = edit.range.end - edit.range.start;
                let new_len = edit.text.chars().count();
                self.selections.adjust_for_edit(start, old_len, new_len);
                running_delta += new_len as isize - old_len as isize;
            }
        }

        let selections_after = self.selections.clone();
        let op_start = self.op_log.len() - resolved_edits.len();
        let op_indices: Vec<usize> = (op_start..self.op_log.len()).collect();

        let group_idx = self.groups.len();
        self.groups.push(EditGroup {
            actor: self.op_log[op_start].actor.clone(),
            op_indices,
            redo_edits: resolved_edits,
            selections_before,
            selections_after,
            undone: false,
        });
        self.undo_stack.push(group_idx);
        self.redo_stack.clear();

        Ok(EditReceipt {
            before_revision,
            after_revision: self.revision,
            changed: true,
            group_id: Some(group_id),
        })
    }

    /// Inserts `text` at every active cursor or replaces every non-empty selection.
    pub fn insert_at_cursors(
        &mut self,
        actor: Actor,
        text: &str,
    ) -> Result<EditReceipt, CoreError> {
        let selections = self.selections.all().to_vec();
        let text_chars = text.chars().count();
        let mut edits = Vec::with_capacity(selections.len());
        let mut next_selections = Vec::with_capacity(selections.len());
        let mut running_delta: isize = 0;

        for sel in selections {
            let range = sel.range();
            let old_len = range.end - range.start;
            let cursor_after =
                (range.start as isize + running_delta + text_chars as isize) as usize;
            running_delta += text_chars as isize - old_len as isize;

            edits.push(TextEdit::replace(range, text));
            next_selections.push(Selection::cursor(cursor_after));
        }

        let primary = self.selections.primary_index();
        self.apply_edit(
            EditRequest::new(actor, edits)
                .with_next_selections(SelectionSet::from_vec(next_selections, primary)),
        )
    }

    /// Deletes each active selection, or one char before each collapsed cursor.
    pub fn backspace_at_cursors(&mut self, actor: Actor) -> Result<EditReceipt, CoreError> {
        let selections = self.selections.all().to_vec();
        let mut edits = Vec::new();
        let mut next_selections = Vec::with_capacity(selections.len());
        let mut running_delta: isize = 0;

        for sel in selections {
            let range = if sel.is_collapsed() {
                if sel.head == 0 {
                    next_selections.push(Selection::cursor(0));
                    continue;
                }
                (sel.head - 1)..sel.head
            } else {
                sel.range()
            };

            let old_len = range.end - range.start;
            let cursor_after = (range.start as isize + running_delta).max(0) as usize;
            running_delta -= old_len as isize;

            edits.push(TextEdit::delete(range));
            next_selections.push(Selection::cursor(cursor_after));
        }

        let primary = self.selections.primary_index();
        self.apply_edit(
            EditRequest::new(actor, edits)
                .with_next_selections(SelectionSet::from_vec(next_selections, primary)),
        )
    }

    /// Deletes each active selection, or one char after each collapsed cursor.
    pub fn delete_forward_at_cursors(&mut self, actor: Actor) -> Result<EditReceipt, CoreError> {
        let selections = self.selections.all().to_vec();
        let len_chars = self.rope.len_chars();
        let mut edits = Vec::new();
        let mut next_selections = Vec::with_capacity(selections.len());
        let mut running_delta: isize = 0;

        for sel in selections {
            let range = if sel.is_collapsed() {
                if sel.head >= len_chars {
                    let pos = (sel.head as isize + running_delta).max(0) as usize;
                    next_selections.push(Selection::cursor(pos));
                    continue;
                }
                sel.head..(sel.head + 1)
            } else {
                sel.range()
            };

            let old_len = range.end - range.start;
            let cursor_after = (range.start as isize + running_delta).max(0) as usize;
            running_delta -= old_len as isize;

            edits.push(TextEdit::delete(range));
            next_selections.push(Selection::cursor(cursor_after));
        }

        let primary = self.selections.primary_index();
        self.apply_edit(
            EditRequest::new(actor, edits)
                .with_next_selections(SelectionSet::from_vec(next_selections, primary)),
        )
    }

    /// Undoes the most recent undoable edit group, restoring its prior selections.
    pub fn undo(&mut self) -> Result<bool, CoreError> {
        let Some(group_idx) = self.undo_stack.pop() else {
            return Ok(false);
        };

        let group = self.groups[group_idx].clone();
        if group.undone {
            return Ok(false);
        }

        let inverse_edits: Vec<TextEdit> = group
            .op_indices
            .iter()
            .map(|&idx| self.op_log[idx].inverse_edit.clone())
            .collect();
        let redo_edits = group.redo_edits;

        // Apply inverse edits directly (back-to-front order inside `commit_edits`).
        // Since `inverse_edits` are recorded in current post-group coordinates when
        // this is the tip of `undo_stack`, if later non-overlapping edits happened via
        // `undo_actor`, we rebase from the last op of this group.
        let group_last_op_rev = group
            .op_indices
            .last()
            .map(|&idx| self.op_log[idx].revision)
            .unwrap_or(self.revision);
        let rebased_inverse = self.rebase_edits_since(&inverse_edits, group_last_op_rev)?;

        self.commit_edits(group.actor.clone(), &rebased_inverse)?;
        self.groups[group_idx].undone = true;
        self.selections = group.selections_before.clone();
        self.selections.clamp(self.rope.len_chars());

        self.redo_stack.push(RedoEntry {
            actor: group.actor,
            edits: redo_edits,
            selections_after: group.selections_after,
        });

        Ok(true)
    }

    /// Redoes the most recently undone edit group.
    pub fn redo(&mut self) -> Result<bool, CoreError> {
        let Some(entry) = self.redo_stack.pop() else {
            return Ok(false);
        };

        let selections_before = self.selections.clone();
        let _group_id = self.commit_edits(entry.actor.clone(), &entry.edits)?;
        self.selections = entry.selections_after.clone();
        self.selections.clamp(self.rope.len_chars());

        let op_start = self.op_log.len() - entry.edits.len();
        let op_indices: Vec<usize> = (op_start..self.op_log.len()).collect();
        let group_idx = self.groups.len();
        self.groups.push(EditGroup {
            actor: entry.actor,
            op_indices,
            redo_edits: entry.edits,
            selections_before,
            selections_after: self.selections.clone(),
            undone: false,
        });
        self.undo_stack.push(group_idx);

        Ok(true)
    }

    /// Undoes the most recent active edit group authored by `actor`, rebasing past later edits.
    pub fn undo_actor(&mut self, actor: &Actor) -> Result<bool, CoreError> {
        let Some(stack_pos) = self
            .undo_stack
            .iter()
            .rposition(|&idx| !self.groups[idx].undone && &self.groups[idx].actor == actor)
        else {
            return Ok(false);
        };

        let group_idx = self.undo_stack[stack_pos];
        let group = self.groups[group_idx].clone();
        let inverse_edits: Vec<TextEdit> = group
            .op_indices
            .iter()
            .map(|&idx| self.op_log[idx].inverse_edit.clone())
            .collect();
        let group_last_op_rev = group
            .op_indices
            .last()
            .map(|&idx| self.op_log[idx].revision)
            .unwrap_or(self.revision);

        let rebased = self.rebase_edits_since(&inverse_edits, group_last_op_rev)?;
        self.commit_edits(actor.clone(), &rebased)?;

        self.groups[group_idx].undone = true;
        self.undo_stack.remove(stack_pos);

        let mut running_delta: isize = 0;
        for edit in &rebased {
            let start = (edit.range.start as isize + running_delta).max(0) as usize;
            let old_len = edit.range.end - edit.range.start;
            let new_len = edit.text.chars().count();
            self.selections.adjust_for_edit(start, old_len, new_len);
            running_delta += new_len as isize - old_len as isize;
        }
        self.selections.clamp(self.rope.len_chars());

        Ok(true)
    }

    /// Rolls the buffer back to the state at `checkpoint_id`, tagged with `actor`.
    pub fn rollback_to_checkpoint(
        &mut self,
        checkpoint_id: CheckpointId,
        actor: Actor,
    ) -> Result<bool, CoreError> {
        let Some(checkpoint) = self
            .checkpoints
            .iter()
            .find(|cp| cp.id == checkpoint_id)
            .cloned()
        else {
            return Err(CoreError::CheckpointNotFound(checkpoint_id));
        };

        if self.revision <= checkpoint.revision {
            return Ok(false);
        }

        let ops_to_invert: Vec<EditOperation> = self
            .op_log
            .iter()
            .filter(|op| op.revision > checkpoint.revision)
            .cloned()
            .collect();

        if ops_to_invert.is_empty() {
            return Ok(false);
        }

        for op in ops_to_invert.iter().rev() {
            self.commit_edits(actor.clone(), std::slice::from_ref(&op.inverse_edit))?;
        }
        self.selections.clamp(self.rope.len_chars());
        self.redo_stack.clear();
        Ok(true)
    }

    /// Moves all cursors one char left (collapsing non-empty selections unless `extend` is `true`).
    pub fn move_left(&mut self, extend: bool) {
        let next: Vec<Selection> = self
            .selections
            .all()
            .iter()
            .map(|&sel| {
                if !extend && !sel.is_collapsed() {
                    Selection::cursor(sel.start())
                } else {
                    let new_head = sel.head.saturating_sub(1);
                    if extend {
                        Selection::new(sel.anchor, new_head)
                    } else {
                        Selection::cursor(new_head)
                    }
                }
            })
            .collect();
        self.selections = SelectionSet::from_vec(next, self.selections.primary_index());
    }

    /// Moves all cursors one char right (collapsing non-empty selections unless `extend` is `true`).
    pub fn move_right(&mut self, extend: bool) {
        let len_chars = self.rope.len_chars();
        let next: Vec<Selection> = self
            .selections
            .all()
            .iter()
            .map(|&sel| {
                if !extend && !sel.is_collapsed() {
                    Selection::cursor(sel.end())
                } else {
                    let new_head = (sel.head + 1).min(len_chars);
                    if extend {
                        Selection::new(sel.anchor, new_head)
                    } else {
                        Selection::cursor(new_head)
                    }
                }
            })
            .collect();
        self.selections = SelectionSet::from_vec(next, self.selections.primary_index());
    }

    /// Moves all cursors one line up, preserving column where possible.
    pub fn move_up(&mut self, extend: bool) {
        self.move_vertical(-1, extend);
    }

    /// Moves all cursors one line down, preserving column where possible.
    pub fn move_down(&mut self, extend: bool) {
        self.move_vertical(1, extend);
    }

    /// Moves all cursors to the start of their current line.
    pub fn move_line_start(&mut self, extend: bool) {
        let next: Vec<Selection> = self
            .selections
            .all()
            .iter()
            .map(|&sel| {
                let (line, _) = self.line_col(sel.head);
                let new_head = self.rope.line_to_char(line);
                if extend {
                    Selection::new(sel.anchor, new_head)
                } else {
                    Selection::cursor(new_head)
                }
            })
            .collect();
        self.selections = SelectionSet::from_vec(next, self.selections.primary_index());
    }

    /// Moves all cursors to the end of their current line (before any line break).
    pub fn move_line_end(&mut self, extend: bool) {
        let next: Vec<Selection> = self
            .selections
            .all()
            .iter()
            .map(|&sel| {
                let (line, _) = self.line_col(sel.head);
                let new_head =
                    self.rope.line_to_char(line) + self.line_char_len_without_newline(line);
                if extend {
                    Selection::new(sel.anchor, new_head)
                } else {
                    Selection::cursor(new_head)
                }
            })
            .collect();
        self.selections = SelectionSet::from_vec(next, self.selections.primary_index());
    }

    fn move_vertical(&mut self, delta_lines: isize, extend: bool) {
        let max_line = self.rope.len_lines().saturating_sub(1);
        let next: Vec<Selection> = self
            .selections
            .all()
            .iter()
            .map(|&sel| {
                let (line, col) = self.line_col(sel.head);
                let new_head = if delta_lines < 0 && line == 0 {
                    0
                } else if delta_lines > 0 && line >= max_line {
                    self.rope.len_chars()
                } else {
                    let target_line =
                        (line as isize + delta_lines).clamp(0, max_line as isize) as usize;
                    self.line_col_to_char(target_line, col)
                };
                if extend {
                    Selection::new(sel.anchor, new_head)
                } else {
                    Selection::cursor(new_head)
                }
            })
            .collect();
        self.selections = SelectionSet::from_vec(next, self.selections.primary_index());
    }

    fn line_char_len_without_newline(&self, line_idx: usize) -> usize {
        let line = self.rope.line(line_idx);
        let mut len = line.len_chars();
        if len > 0 && line.char(len - 1) == '\n' {
            len -= 1;
            if len > 0 && line.char(len - 1) == '\r' {
                len -= 1;
            }
        }
        len
    }

    fn resolve_request_edits(&self, request: &EditRequest) -> Result<Vec<TextEdit>, CoreError> {
        let mut edits = request.edits.clone();
        edits.sort_by_key(|e| (e.range.start, e.range.end));

        for pair in edits.windows(2) {
            if pair[0].range.end > pair[1].range.start
                || (pair[0].range.start == pair[0].range.end
                    && pair[1].range.start == pair[1].range.end
                    && pair[0].range.start == pair[1].range.start)
            {
                return Err(CoreError::OverlappingEdits);
            }
        }

        if let Some(base_rev) = request.base_revision
            && base_rev != self.revision
        {
            edits = self.rebase_edits_since(&edits, base_rev)?;
        }

        let len_chars = self.rope.len_chars();
        for edit in &edits {
            if edit.range.start > edit.range.end || edit.range.end > len_chars {
                return Err(CoreError::OutOfBounds {
                    start: edit.range.start,
                    end: edit.range.end,
                    len: len_chars,
                });
            }
        }

        Ok(edits)
    }

    fn rebase_edits_since(
        &self,
        edits: &[TextEdit],
        base_revision: Revision,
    ) -> Result<Vec<TextEdit>, CoreError> {
        let mut rebased = edits.to_vec();
        for op in self.op_log.iter().filter(|op| op.revision > base_revision) {
            for edit in &mut rebased {
                *edit = rebase_edit_over(edit, &op.applied_edit, base_revision, self.revision)?;
            }
        }
        Ok(rebased)
    }

    /// Commits sorted, non-overlapping edits to the rope and records them in `op_log`.
    fn commit_edits(&mut self, actor: Actor, edits: &[TextEdit]) -> Result<u64, CoreError> {
        let group_id = self.next_group_id;
        self.next_group_id += 1;

        // Compute the post-batch applied coordinates (accounting for earlier edits in the batch)
        // while mutating the rope back-to-front so each edit's original `range` remains valid.
        let mut batch_deltas = Vec::with_capacity(edits.len());
        let mut running_delta: isize = 0;
        for edit in edits {
            batch_deltas.push(running_delta);
            running_delta += edit.delta();
        }

        let mut recorded_ops = Vec::with_capacity(edits.len());
        for (idx, edit) in edits.iter().enumerate().rev() {
            let len_chars = self.rope.len_chars();
            if edit.range.start > edit.range.end || edit.range.end > len_chars {
                return Err(CoreError::OutOfBounds {
                    start: edit.range.start,
                    end: edit.range.end,
                    len: len_chars,
                });
            }
            let replaced = self.rope.slice(edit.range.clone()).to_string();
            self.rope.remove(edit.range.clone());
            self.rope.insert(edit.range.start, &edit.text);

            let delta_before = batch_deltas[idx];
            let applied_start = (edit.range.start as isize + delta_before).max(0) as usize;
            let applied_end = (edit.range.end as isize + delta_before).max(0) as usize;
            let new_len = edit.text.chars().count();

            let applied_edit = TextEdit {
                range: applied_start..applied_end,
                text: edit.text.clone(),
            };
            let inverse_edit = TextEdit {
                range: applied_start..(applied_start + new_len),
                text: replaced,
            };

            recorded_ops.push((applied_edit, inverse_edit));
        }

        recorded_ops.reverse();
        for (applied_edit, inverse_edit) in recorded_ops {
            self.revision = self.revision.next();
            let op_id = OpId(self.next_op_id);
            self.next_op_id += 1;
            self.op_log.push(EditOperation {
                id: op_id,
                revision: self.revision,
                group_id,
                actor: actor.clone(),
                applied_edit,
                inverse_edit,
            });
        }

        Ok(group_id)
    }
}

#[cfg(test)]
mod tests {
    use super::{Buffer, BufferId};
    use crate::actor::Actor;
    use crate::edit::{CoreError, EditRequest, TextEdit};
    use crate::selection::Selection;

    #[test]
    fn type_backspace_and_save_dirty_tracking() {
        let mut buf = Buffer::new(BufferId(1), None);
        assert!(!buf.is_dirty());

        buf.insert_at_cursors(Actor::Human, "hello world").unwrap();
        assert_eq!(buf.text(), "hello world");
        assert!(buf.is_dirty());
        assert_eq!(buf.selections().primary(), Selection::cursor(11));

        buf.backspace_at_cursors(Actor::Human).unwrap();
        assert_eq!(buf.text(), "hello worl");

        buf.mark_saved(None);
        assert!(!buf.is_dirty());
    }

    #[test]
    fn multi_cursor_insert_backspace_and_undo_redo() {
        let mut buf = Buffer::from_text(BufferId(1), None, "foo\nbar");
        buf.set_selections(crate::selection::SelectionSet::single(0));
        buf.add_cursor(4);

        buf.insert_at_cursors(Actor::Human, "let ").unwrap();
        assert_eq!(buf.text(), "let foo\nlet bar");
        assert_eq!(
            buf.selections().all(),
            &[Selection::cursor(4), Selection::cursor(12)]
        );

        assert!(buf.undo().unwrap());
        assert_eq!(buf.text(), "foo\nbar");
        assert_eq!(
            buf.selections().all(),
            &[Selection::cursor(0), Selection::cursor(4)]
        );

        assert!(buf.redo().unwrap());
        assert_eq!(buf.text(), "let foo\nlet bar");

        buf.backspace_at_cursors(Actor::Human).unwrap();
        assert_eq!(buf.text(), "letfoo\nletbar");
    }

    #[test]
    fn concurrent_actor_rebase_and_per_actor_undo() {
        let mut buf = Buffer::from_text(BufferId(1), None, "fn main() {}\n");
        let base_rev = buf.revision();

        // Human types a comment at the top while an agent prepares an edit at the bottom.
        buf.apply_edit(EditRequest::new(
            Actor::Human,
            vec![TextEdit::insert(0, "// hi\n")],
        ))
        .unwrap();

        let agent = Actor::Agent("coder".to_string());
        buf.apply_edit(
            EditRequest::new(agent.clone(), vec![TextEdit::insert(11, "println!();")])
                .with_base_revision(base_rev),
        )
        .unwrap();
        assert_eq!(buf.text(), "// hi\nfn main() {println!();}\n");

        // Human adds another line after agent edit.
        buf.apply_edit(EditRequest::new(
            Actor::Human,
            vec![TextEdit::insert(buf.len_chars(), "// end\n")],
        ))
        .unwrap();

        // Per-actor undo reverts only the agent's edit without losing human edits!
        assert!(buf.undo_actor(&agent).unwrap());
        assert_eq!(buf.text(), "// hi\nfn main() {}\n// end\n");
    }

    #[test]
    fn stale_overlapping_edit_returns_conflict() {
        let mut buf = Buffer::from_text(BufferId(1), None, "let x = 1;");
        let base_rev = buf.revision();

        buf.apply_edit(EditRequest::new(
            Actor::Human,
            vec![TextEdit::replace(4..9, "y = 2")],
        ))
        .unwrap();

        let res = buf.apply_edit(
            EditRequest::new(
                Actor::Agent("coder".to_string()),
                vec![TextEdit::replace(4..9, "z = 3")],
            )
            .with_base_revision(base_rev),
        );
        assert!(matches!(res, Err(CoreError::EditConflict { .. })));
    }

    #[test]
    fn checkpoint_rollback_reverts_subsequent_edits() {
        let mut buf = Buffer::from_text(BufferId(1), None, "alpha");
        let cp = buf.create_checkpoint("before-agent");
        let agent = Actor::Agent("coder".to_string());

        buf.apply_edit(EditRequest::new(
            agent.clone(),
            vec![TextEdit::insert(5, " beta")],
        ))
        .unwrap();
        buf.apply_edit(EditRequest::new(
            agent,
            vec![TextEdit::insert(10, " gamma")],
        ))
        .unwrap();
        assert_eq!(buf.text(), "alpha beta gamma");

        assert!(buf.rollback_to_checkpoint(cp, Actor::Human).unwrap());
        assert_eq!(buf.text(), "alpha");
    }

    #[test]
    fn cursor_vertical_and_line_navigation() {
        let mut buf = Buffer::from_text(BufferId(1), None, "hello\nworld!\nhi");
        buf.set_selections(crate::selection::SelectionSet::single(2)); // he|llo
        buf.move_down(false);
        assert_eq!(buf.selections().primary(), Selection::cursor(8)); // wo|rld!
        buf.move_line_end(true);
        assert_eq!(buf.selections().primary(), Selection::new(8, 12)); // wo[rld!]
        buf.move_line_start(false);
        assert_eq!(buf.selections().primary(), Selection::cursor(6)); // |world!
        buf.move_up(false);
        assert_eq!(buf.selections().primary(), Selection::cursor(0)); // |hello
    }
}
