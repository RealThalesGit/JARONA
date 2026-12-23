//! Renaming of one variable in a statement list, nested functions included.

use super::ast::*;
use super::walk::Walk;

/// Replace every reference to (and declaration of) `from` by `to`.  The
/// caller makes sure that no nested scope declares either name for a
/// variable of its own.
pub(super) fn rename(body: &mut [Stmt], from: &str, to: &str) {
    Rename { from, to }.stmts(body);
}

struct Rename<'a> {
    from: &'a str,
    to: &'a str,
}

impl Walk for Rename<'_> {
    fn id(&mut self, name: &mut String) {
        if name == self.from {
            *name = self.to.to_string();
        }
    }
}
