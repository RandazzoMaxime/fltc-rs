//! The functions that may depend on the fields of a struct: those that write one of its names, or the
//! name of a field that changed. Unlike other items, a struct is named in signatures and types all over,
//! which says nothing about its fields.

use std::collections::{HashMap, HashSet};

use ftl_syntax::lex::{IDENT, TEXT, Tokens, kw};

use crate::Session;
use crate::mentions::Scan;
use crate::rules::text_of;

impl Session {
    /// The functions, by tree and node, that may build, take apart or reach into struct `name`, which has
    /// other `fields`. An error if something outside of functions may depend on them.
    pub(crate) fn users(&self, scan: &Scan, name: u32, fields: &[u32], variants: &[u32], crates: &[usize]) -> Result<Vec<(u32, u32)>, String> {
        let trees: Vec<u32> =
            crates.iter().flat_map(|&k| self.crates[k].asts.clone()).filter(|&a| a < scan.new_asts).chain(scan.new_asts..self.asts.len() as u32).collect();
        let trees: Vec<u32> = trees.into_iter().filter(|a| !scan.skip.contains(a)).collect();
        let names = self.other_names(name, &trees);
        // And those of the types that have it in them, whose sizes are others too.
        let holding = self.holding(&names, &trees);
        // Who imports all variants of an enum would not see those that came.
        if !variants.is_empty() && trees.iter().any(|&a| self.imports_all_of(a, &names)) {
            return Err("all variants of an enum are imported".into());
        }
        // Also what `use .. as` calls a variant.
        let variants: HashSet<u32> = variants.iter().flat_map(|&v| self.other_names(v, &trees)).collect();
        let word = |w: &str| self.names.find(w.as_bytes());
        // Which give a length or a value to what is outside of functions.
        let sized: Vec<u32> = ["size_of", "align_of", "size_of_val", "align_of_val", "offset_of"].iter().filter_map(|w| word(w)).collect();
        let transmute = word("transmute");
        let mut callers: HashMap<u32, (u32, u32)> = self.inside.iter().map(|(&at, &b)| (b, at)).collect();
        self.file_trees.iter().for_each(|f| _ = callers.remove(&f.0));
        let mut out = vec![];
        for a in trees {
            let t = &self.asts[a as usize].tokens;
            let bodies = self.bodies(a);
            let own = self.blocks_of_impls(a, &names);
            if !self.in_a_body(a, &callers, scan) {
                // What is in an old body or item is gone.
                let gone = scan.dead.iter().filter(|d| d.0 == a).map(|d| (d.1, d.2, 0));
                let inside: Vec<_> = bodies.iter().copied().chain(gone).collect();
                self.outside_values(a, &inside, &holding, &sized)?;
            }
            for k in 0..t.len() {
                let named = match t.kind[k] {
                    IDENT => {
                        let w = t.data[k];
                        // A field that changed is reached with a `.` and no `(`; literals and patterns name the struct.
                        let called = k + 1 < t.len() && matches!(t.kind[k + 1], b'(' | b':');
                        let reached = k > 0 && t.kind[k - 1] == b'.' && !(k > 1 && t.kind[k - 2] == b'.') && !called && fields.contains(&w);
                        names.contains(&w)
                            || variants.contains(&w)
                            || reached
                            || Some(w) == transmute
                            || sized.contains(&w)
                            || w == kw::Self_ && own.iter().any(|r| r.0 < k && k < r.1)
                    }
                    TEXT => {
                        let s = text_of(&self.text, t.start[k]);
                        s.contains('{') && names.iter().any(|&n| s.contains(&format!("{{{}", self.names.get(n))))
                    }
                    _ => false,
                };
                if !named {
                    continue;
                }
                let (mut a, mut k) = (a, k);
                loop {
                    if scan.dead.iter().any(|d| d.0 == a && (d.1..d.2).contains(&k)) || a < scan.new_asts && self.is_dead(a, k as u32) {
                        break;
                    }
                    let found = self.bodies(a).into_iter().filter(|b| (b.0..b.1).contains(&k)).min_by_key(|b| b.1 - b.0);
                    if let Some((from, _, node)) = found {
                        if crate::mentions::in_local_value(&self.asts[a as usize].tokens, from, k) {
                            return Err("a struct is in a constant in a body".into());
                        }
                        out.push((a, node));
                        break;
                    }
                    // What a macro wrote belongs to where it is.
                    let Some(&(from, node)) = callers.get(&a) else { break };
                    k = self.asts[from as usize].nodes[node as usize].tok as usize;
                    a = from;
                }
            }
        }
        out.sort_unstable();
        out.dedup();
        Ok(out)
    }

    /// The functions, by tree and node, that write `.name` or `::name` with one of these names.
    pub fn writing(&self, names: &HashSet<u32>, skip: &[u32], crates: &[usize]) -> Vec<(u32, u32)> {
        let mut callers: HashMap<u32, (u32, u32)> = self.inside.iter().map(|(&at, &b)| (b, at)).collect();
        self.file_trees.iter().for_each(|f| _ = callers.remove(&f.0));
        let mut bodies: HashMap<u32, Vec<(usize, usize, u32)>> = HashMap::new();
        let mut out = vec![];
        for a in crates.iter().flat_map(|&k| self.crates[k].asts.clone()).filter(|a| !skip.contains(a)) {
            let t = &self.asts[a as usize].tokens;
            for k in 2..t.len() {
                let reached = t.kind[k - 1] == b'.' && t.kind[k - 2] != b'.' || t.kind[k - 1] == b':' && t.kind[k - 2] == b':';
                if !(t.kind[k] == IDENT && reached && names.contains(&t.data[k])) {
                    continue;
                }
                let (mut a, mut k) = (a, k);
                loop {
                    if self.is_dead(a, k as u32) {
                        break;
                    }
                    let found = bodies.entry(a).or_insert_with(|| self.bodies(a)).iter().filter(|b| (b.0..b.1).contains(&k)).min_by_key(|b| b.1 - b.0);
                    if let Some(&(.., node)) = found {
                        out.push((a, node));
                        break;
                    }
                    let Some(&(from, node)) = callers.get(&a) else { break };
                    k = self.asts[from as usize].nodes[node as usize].tok as usize;
                    a = from;
                }
            }
        }
        out.sort_unstable();
        out.dedup();
        out
    }

    /// Whether a tree is what a macro in a function wrote, or one that is gone.
    fn in_a_body(&self, mut a: u32, callers: &HashMap<u32, (u32, u32)>, scan: &Scan) -> bool {
        while let Some(&(from, node)) = callers.get(&a) {
            let k = self.asts[from as usize].nodes[node as usize].tok as usize;
            if self.bodies(from).iter().any(|b| (b.0..b.1).contains(&k)) || scan.dead.iter().any(|d| d.0 == from && (d.1..d.2).contains(&k)) {
                return true;
            }
            a = from;
        }
        false
    }

    /// The name and all that `use .. as` and `type` give it.
    fn other_names(&self, name: u32, trees: &[u32]) -> HashSet<u32> {
        let mut out = HashSet::from([name]);
        loop {
            let before = out.len();
            for &a in trees {
                let t = &self.asts[a as usize].tokens;
                let is = |k: usize, w: u32| t.kind[k] == IDENT && t.data[k] == w;
                let blocks = self.blocks_of_impls(a, &out);
                for k in 0..t.len().saturating_sub(2) {
                    if is(k, kw::as_) && k > 0 && t.kind[k - 1] == IDENT && out.contains(&t.data[k - 1]) && t.kind[k + 1] == IDENT {
                        out.insert(t.data[k + 1]);
                    }
                    if is(k, kw::type_) && t.kind[k + 1] == IDENT {
                        let mine = blocks.iter().any(|r| r.0 < k && k < r.1);
                        let end = (k + 2..t.len()).find(|&j| t.kind[j] == b';').unwrap_or(t.len());
                        if (k + 2..end).any(|j| t.kind[j] == IDENT && (out.contains(&t.data[j]) || mine && t.data[j] == kw::Self_)) {
                            out.insert(t.data[k + 1]);
                        }
                    }
                }
            }
            if out.len() == before {
                return out;
            }
        }
    }

    /// `names` and the types that have one of them in their fields or variants.
    fn holding(&self, names: &HashSet<u32>, trees: &[u32]) -> HashSet<u32> {
        let mut out = names.clone();
        loop {
            let before = out.len();
            for &a in trees {
                let t = &self.asts[a as usize].tokens;
                for k in 0..t.len().saturating_sub(2) {
                    if t.kind[k] != IDENT || ![kw::struct_, kw::enum_, kw::union_].contains(&t.data[k]) || t.kind[k + 1] != IDENT {
                        continue;
                    }
                    let mut open = k + 2;
                    while open < t.len() && !matches!(t.kind[open], b'{' | b'(' | b';') {
                        open += 1;
                    }
                    if open < t.len() && t.kind[open] != b';' && (open..t.data[open] as usize).any(|j| t.kind[j] == IDENT && out.contains(&t.data[j])) {
                        out.insert(t.data[k + 1]);
                    }
                }
            }
            if out.len() == before {
                return out;
            }
        }
    }

    /// Whether a `use` has a `*` and one of these names, or `Self`.
    fn imports_all_of(&self, a: u32, names: &HashSet<u32>) -> bool {
        let t: &Tokens = &self.asts[a as usize].tokens;
        (0..t.len()).filter(|&k| t.kind[k] == IDENT && t.data[k] == kw::use_).any(|k| {
            let end = (k..t.len()).find(|&j| t.kind[j] == b';').unwrap_or(t.len());
            (k..end).any(|j| t.kind[j] == b'*') && (k..end).any(|j| t.kind[j] == IDENT && (names.contains(&t.data[j]) || t.data[j] == kw::Self_))
        })
    }

    /// The braces of the impls whose header has one of these names: in them, `Self` may mean it.
    fn blocks_of_impls(&self, a: u32, names: &HashSet<u32>) -> Vec<(usize, usize)> {
        let t: &Tokens = &self.asts[a as usize].tokens;
        let mut out = vec![];
        for k in 0..t.len() {
            if t.kind[k] != IDENT || t.data[k] != kw::impl_ {
                continue;
            }
            let mut j = k + 1;
            let mut found = false;
            while j < t.len() && !matches!(t.kind[j], b'{' | b';' | b'}' | b')' | b'=' | b',') {
                found |= t.kind[j] == IDENT && names.contains(&t.data[j]);
                j = if matches!(t.kind[j], b'(' | b'[') { t.data[j] as usize + 1 } else { j + 1 };
            }
            if found && j < t.len() && t.kind[j] == b'{' {
                out.push((j, t.data[j] as usize));
            }
        }
        out
    }

    /// An error if a constant, a static or an array length outside of functions may depend on the struct.
    fn outside_values(&self, a: u32, bodies: &[(usize, usize, u32)], names: &HashSet<u32>, sized: &[u32]) -> Result<(), String> {
        let t = &self.asts[a as usize].tokens;
        let inside = |k: usize| bodies.iter().any(|b| (b.0..b.1).contains(&k));
        let mut k = 0;
        while k < t.len() {
            // Which type is asked for is in the `<..>` behind it, or not said.
            let of_it = || {
                let end = (k + 1..t.len()).find(|&j| matches!(t.kind[j], b'(' | b';' | b'{' | b'}')).unwrap_or(t.len());
                let said = (k + 1..end).any(|j| t.kind[j] == b'<');
                !said || (k + 1..end).any(|j| t.kind[j] == IDENT && names.contains(&t.data[j]))
            };
            // Not the name in a `use`.
            let is_call = || k + 1 < t.len() && matches!(t.kind[k + 1], b'(' | b':');
            if t.kind[k] == IDENT && sized.contains(&t.data[k]) && !inside(k) && !self.is_dead(a, k as u32) && is_call() && of_it() {
                let at = self.place(a, k as u32);
                return Err(format!("a size outside of functions, at {}{}", at.0, at.1));
            }
            let is_value =
                t.kind[k] == IDENT && matches!(t.data[k], kw::const_ | kw::static_) && k + 2 < t.len() && t.kind[k + 1] == IDENT && t.kind[k + 2] == b':';
            // The length of `[T; N]`.
            let is_length = t.kind[k] == b'[';
            if (is_value || is_length) && !inside(k) && !self.is_dead(a, k as u32) {
                let mut j = if is_length { k + 1 } else { k + 3 };
                let mut after = is_value;
                while j < t.len() && !matches!(t.kind[j], b']' | b'}' | b')') && !(is_value && t.kind[j] == b';') {
                    after |= t.kind[j] == b';';
                    if after && t.kind[j] == IDENT && names.contains(&t.data[j]) {
                        return Err(format!("`{}` is in a value outside of functions", self.names.get(t.data[j])));
                    }
                    if after && matches!(t.kind[j], b'(' | b'[' | b'{') {
                        let end = t.data[j] as usize;
                        if (j..end).any(|x| t.kind[x] == IDENT && names.contains(&t.data[x])) {
                            return Err("a struct is in a value outside of functions".into());
                        }
                        j = end;
                    }
                    j += 1;
                }
            }
            k += 1;
        }
        Ok(())
    }
}
