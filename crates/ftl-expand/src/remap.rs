//! A session that goes on where its files are elsewhere, as in another worktree.

use std::path::PathBuf;

use crate::Session;

impl Session {
    /// `at` gives what a path or the value of a variable is now.
    pub fn moved(&mut self, at: &dyn Fn(&str) -> String) {
        let path = |p: &mut PathBuf| {
            if let Some(s) = p.to_str() {
                *p = at(s).into();
            }
        };
        self.files.iter_mut().for_each(|f| path(&mut f.1));
        if let Some(b) = &mut self.base {
            path(b);
        }
        for c in &mut self.crates {
            path(&mut c.unit.root);
            if let Some(s) = &mut c.unit.server {
                path(s);
            }
            c.unit.dir = at(&c.unit.dir);
            c.unit.env.iter_mut().for_each(|e| e.1 = at(&e.1));
        }
        let embedded = std::mem::take(&mut *self.embedded.borrow_mut());
        self.embedded.borrow_mut().extend(embedded.into_iter().map(|mut p| {
            path(&mut p);
            p
        }));
        let all = std::mem::take(&mut *self.baked.borrow_mut());
        self.baked.borrow_mut().extend(all.into_iter().map(|(k, v)| (k, at(&v))));
        let all = std::mem::take(&mut *self.baked_in.borrow_mut());
        self.baked_in.borrow_mut().extend(all.into_iter().map(|(k, d, v)| (k, d, at(&v))));
        let read = std::mem::take(&mut *self.read.borrow_mut());
        self.read.borrow_mut().extend(read.into_iter().map(|(k, mut p)| {
            path(&mut p);
            (k, p)
        }));
    }

    /// The functions that have a value with a path in their code, by crate and definition.
    pub fn baked_bodies(&self) -> Vec<(usize, u32, String)> {
        self.baked_in.borrow().iter().cloned().collect()
    }

    /// The crates that have the name of a directory of this build in their code, each with such a name: a
    /// variable that `env!` or a macro put there, or the name of a file that a panic or `file!` shows.
    pub fn baked_values(&self) -> Vec<(usize, String)> {
        let mut all: Vec<(usize, String)> = self.baked.borrow().iter().cloned().collect();
        let shown = self.shown_whole.borrow();
        if !shown.is_empty() {
            for (k, f) in self.files.iter().enumerate() {
                let tree = self.file_trees[k].0;
                if shown.contains(&f.1)
                    && let Some(krate) = self.crates.iter().position(|c| c.asts.contains(&tree))
                {
                    all.push((krate, f.1.display().to_string()));
                }
            }
        }
        all
    }
}
