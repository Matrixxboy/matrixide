//! Cursor and multi-cursor selection primitives (in Unicode scalar / char offsets).

use std::ops::Range;

/// A single cursor or selection range in char offsets (`0..=len_chars`).
///
/// When `anchor == head`, the selection is a collapsed caret.
/// `head` may be before or after `anchor` (backward vs forward selection).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Selection {
    /// Fixed end of the selection (where dragging/extending started).
    pub anchor: usize,
    /// Moving end of the selection (the active caret position).
    pub head: usize,
}

impl Selection {
    /// Creates a selection from explicit `anchor` and `head` char offsets.
    #[must_use]
    pub const fn new(anchor: usize, head: usize) -> Self {
        Self { anchor, head }
    }

    /// Creates a collapsed cursor at `pos`.
    #[must_use]
    pub const fn cursor(pos: usize) -> Self {
        Self {
            anchor: pos,
            head: pos,
        }
    }

    /// Returns the inclusive-exclusive ordered char range `start..end`.
    #[must_use]
    pub fn range(self) -> Range<usize> {
        self.start()..self.end()
    }

    /// Returns the smaller of `anchor` and `head`.
    #[must_use]
    pub const fn start(self) -> usize {
        if self.anchor <= self.head {
            self.anchor
        } else {
            self.head
        }
    }

    /// Returns the larger of `anchor` and `head`.
    #[must_use]
    pub const fn end(self) -> usize {
        if self.anchor >= self.head {
            self.anchor
        } else {
            self.head
        }
    }

    /// Returns `true` when `anchor == head`.
    #[must_use]
    pub const fn is_collapsed(self) -> bool {
        self.anchor == self.head
    }

    /// Returns the number of selected chars.
    #[must_use]
    pub const fn len(self) -> usize {
        self.end() - self.start()
    }

    /// Returns `true` when zero chars are selected (`is_collapsed()`).
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.is_collapsed()
    }

    /// Clamps both endpoints to `0..=max_char`.
    #[must_use]
    pub fn clamp(self, max_char: usize) -> Self {
        Self {
            anchor: self.anchor.min(max_char),
            head: self.head.min(max_char),
        }
    }

    /// Adjusts this selection after replacing `start..start + old_len` with `new_len` chars.
    #[must_use]
    pub fn adjust_for_edit(self, start: usize, old_len: usize, new_len: usize) -> Self {
        let end = start + old_len;
        let adjust_offset = |pos: usize| -> usize {
            if pos <= start {
                pos
            } else if pos >= end {
                let delta = new_len as isize - old_len as isize;
                (pos as isize + delta).max(0) as usize
            } else {
                start + new_len
            }
        };

        Self {
            anchor: adjust_offset(self.anchor),
            head: adjust_offset(self.head),
        }
    }
}

/// A non-empty, sorted, non-overlapping set of selections (supporting multi-cursor).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectionSet {
    selections: Vec<Selection>,
    primary: usize,
}

impl Default for SelectionSet {
    fn default() -> Self {
        Self::single(0)
    }
}

impl SelectionSet {
    /// Creates a selection set with a single collapsed cursor at `pos`.
    #[must_use]
    pub fn single(pos: usize) -> Self {
        Self {
            selections: vec![Selection::cursor(pos)],
            primary: 0,
        }
    }

    /// Creates a selection set from a single [`Selection`].
    #[must_use]
    pub fn from_selection(selection: Selection) -> Self {
        Self {
            selections: vec![selection],
            primary: 0,
        }
    }

    /// Creates a normalized selection set from a list of selections, falling back to cursor `0` if empty.
    #[must_use]
    pub fn from_vec(selections: Vec<Selection>, primary: usize) -> Self {
        if selections.is_empty() {
            return Self::default();
        }
        let clamped_primary = primary.min(selections.len() - 1);
        let mut set = Self {
            selections,
            primary: clamped_primary,
        };
        set.normalize();
        set
    }

    /// Returns all normalized selections in ascending order.
    #[must_use]
    pub fn all(&self) -> &[Selection] {
        &self.selections
    }

    /// Returns the number of active selections/cursors.
    #[must_use]
    pub fn len(&self) -> usize {
        self.selections.len()
    }

    /// Always returns `false` because a `SelectionSet` preserves at least one cursor.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.selections.is_empty()
    }

    /// Returns the index of the primary selection.
    #[must_use]
    pub const fn primary_index(&self) -> usize {
        self.primary
    }

    /// Returns the primary selection.
    #[must_use]
    pub fn primary(&self) -> Selection {
        self.selections[self.primary]
    }

    /// Adds a collapsed cursor at `pos` and makes it the primary cursor.
    pub fn add_cursor(&mut self, pos: usize) {
        self.add_selection(Selection::cursor(pos));
    }

    /// Adds a selection and makes it the primary selection after normalization.
    pub fn add_selection(&mut self, selection: Selection) {
        self.selections.push(selection);
        self.primary = self.selections.len() - 1;
        self.normalize();
    }

    /// Collapses back to just the primary selection.
    pub fn clear_secondary(&mut self) {
        let primary = self.primary();
        self.selections = vec![primary];
        self.primary = 0;
    }

    /// Replaces all selections with `0..len_chars`.
    pub fn select_all(&mut self, len_chars: usize) {
        self.selections = vec![Selection::new(0, len_chars)];
        self.primary = 0;
    }

    /// Clamps all selections to `0..=max_char` and re-normalizes.
    pub fn clamp(&mut self, max_char: usize) {
        for sel in &mut self.selections {
            *sel = sel.clamp(max_char);
        }
        self.normalize();
    }

    /// Adjusts every selection for a single edit `(start, old_len, new_len)`.
    pub fn adjust_for_edit(&mut self, start: usize, old_len: usize, new_len: usize) {
        for sel in &mut self.selections {
            *sel = sel.adjust_for_edit(start, old_len, new_len);
        }
        self.normalize();
    }

    /// Sorts selections by start offset and merges overlapping or duplicate ranges.
    fn normalize(&mut self) {
        if self.selections.is_empty() {
            self.selections.push(Selection::cursor(0));
            self.primary = 0;
            return;
        }

        let primary_target = self.selections[self.primary];
        let mut tagged: Vec<(Selection, bool)> = self
            .selections
            .iter()
            .enumerate()
            .map(|(i, &s)| (s, i == self.primary))
            .collect();

        tagged.sort_by_key(|(s, _)| (s.start(), s.end()));

        let mut merged: Vec<(Selection, bool)> = Vec::with_capacity(tagged.len());
        for (sel, is_primary) in tagged {
            if let Some((last, last_primary)) = merged.last_mut()
                && selections_overlap(*last, sel)
            {
                let start = last.start().min(sel.start());
                let end = last.end().max(sel.end());
                let backward = if is_primary {
                    sel.head < sel.anchor
                } else {
                    last.head < last.anchor
                };
                *last = if backward {
                    Selection::new(end, start)
                } else {
                    Selection::new(start, end)
                };
                *last_primary |= is_primary;
                continue;
            }
            merged.push((sel, is_primary));
        }

        self.primary = merged
            .iter()
            .position(|(_, is_p)| *is_p)
            .or_else(|| {
                merged
                    .iter()
                    .position(|(s, _)| s.start() == primary_target.start())
            })
            .unwrap_or(0);
        self.selections = merged.into_iter().map(|(s, _)| s).collect();
    }
}

fn selections_overlap(a: Selection, b: Selection) -> bool {
    if a.is_collapsed() && b.is_collapsed() {
        return a.start() == b.start();
    }
    if a.is_collapsed() {
        return a.start() >= b.start() && a.start() <= b.end();
    }
    if b.is_collapsed() {
        return b.start() >= a.start() && b.start() <= a.end();
    }
    a.start() < b.end() && b.start() < a.end()
}

#[cfg(test)]
mod tests {
    use super::{Selection, SelectionSet};

    #[test]
    fn selection_set_sorts_and_merges_overlaps() {
        let mut set = SelectionSet::single(10);
        set.add_cursor(2);
        set.add_selection(Selection::new(1, 5));

        assert_eq!(set.all(), &[Selection::new(1, 5), Selection::cursor(10)]);
    }

    #[test]
    fn selection_set_deduplicates_identical_cursors() {
        let mut set = SelectionSet::single(4);
        set.add_cursor(4);
        assert_eq!(set.all(), &[Selection::cursor(4)]);
        assert_eq!(set.primary_index(), 0);
    }

    #[test]
    fn selection_adjusts_after_insert_and_delete() {
        let sel = Selection::new(8, 12);
        let after_insert = sel.adjust_for_edit(2, 0, 3);
        assert_eq!(after_insert, Selection::new(11, 15));

        let after_delete = after_insert.adjust_for_edit(2, 3, 0);
        assert_eq!(after_delete, Selection::new(8, 12));
    }
}
