//! The stack of open elements. Not part of upstream html5ever, see CHANGES.txt.
use std::{cell::Cell, ops::Deref};

/// Remembers for every entry whether a `p` element is in button scope there. Upstream walks down the whole stack for
/// each block start tag, so a page with n nested elements costs n * n steps.
///
/// Reads go through `Deref`; every change has its own method, which drops the answers it makes invalid.
pub(super) struct OpenElems<Handle> {
    elems: Vec<Handle>,
    /// Answers for the entries from the bottom up. Filled when asked for, so a push costs nothing extra.
    p_in_scope: Vec<bool>,
    /// Where `is_open` found its element last time.
    last_open: Cell<usize>,
}

impl<Handle> Default for OpenElems<Handle> {
    fn default() -> Self {
        OpenElems {
            elems: Vec::new(),
            p_in_scope: Vec::new(),
            last_open: Cell::new(0),
        }
    }
}

impl<Handle> Deref for OpenElems<Handle> {
    type Target = [Handle];
    fn deref(&self) -> &[Handle] {
        &self.elems
    }
}

impl<Handle> OpenElems<Handle> {
    pub(super) fn push(&mut self, h: Handle) {
        self.elems.push(h);
    }
    pub(super) fn pop(&mut self) -> Option<Handle> {
        let h = self.elems.pop();
        self.p_in_scope.truncate(self.elems.len());
        h
    }
    pub(super) fn truncate(&mut self, len: usize) {
        self.elems.truncate(len);
        self.p_in_scope.truncate(len);
    }
    pub(super) fn insert(&mut self, i: usize, h: Handle) {
        self.elems.insert(i, h);
        self.p_in_scope.truncate(i);
    }
    pub(super) fn replace(&mut self, i: usize, h: Handle) {
        self.elems[i] = h;
        self.p_in_scope.truncate(i);
    }
    pub(super) fn remove(&mut self, i: usize) -> Handle {
        self.p_in_scope.truncate(i);
        self.elems.remove(i)
    }
    pub(super) fn take(&mut self) -> Vec<Handle> {
        self.p_in_scope.clear();
        std::mem::take(&mut self.elems)
    }

    /// `kind`: `Some(true)` for a `p` element, `Some(false)` for an element that ends the button scope, else `None`.
    pub(super) fn p_in_button_scope(&mut self, kind: impl Fn(&Handle) -> Option<bool>) -> bool {
        let mut last = self.p_in_scope.last().copied().unwrap_or(false);
        for h in &self.elems[self.p_in_scope.len()..] {
            last = kind(h).unwrap_or(last);
            self.p_in_scope.push(last);
        }
        last
    }

    /// Is the element for which `same` is true on the stack?
    pub(super) fn is_open(&self, same: impl Fn(&Handle) -> bool) -> bool {
        // Text asks this again and again for the same formatting element, which can be far down.
        if self.elems.get(self.last_open.get()).is_some_and(&same) {
            return true;
        }
        let found = self.elems.iter().rposition(same);
        if let Some(i) = found {
            self.last_open.set(i);
        }
        found.is_some()
    }
}
