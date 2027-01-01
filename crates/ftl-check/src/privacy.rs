//! Names, fields and methods that are not visible where they are used.

use ftl_lower::Low;
use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Expr, Id, P, Pid, Tree};
use ftl_types::ty::*;

use crate::Problem;

struct Check<'a, 'b> {
    low: &'a mut Low<'b>,
    tree: &'a Tree,
    /// The scope that the body is in.
    from: u32,
    krate: u32,
    /// Whether the crate asks for no feature, once that is needed.
    plain: Option<bool>,
    out: &'a mut Vec<Problem>,
}

pub fn body(low: &mut Low, d: u32, tree: &Tree, out: &mut Vec<Problem>) {
    if tree.spans.len() != tree.exprs.len() || tree.pat_spans.len() != tree.pats.len() {
        return;
    }
    let def = low.c.r.defs[d as usize];
    let mut check = Check { low, tree, from: def.within, krate: def.krate, plain: None, out };
    for k in 0..tree.exprs.len() {
        check.expr(k as Id);
    }
    for k in 0..tree.pats.len() {
        check.pattern(k as Pid);
    }
}

/// Paths, of which the resolver keeps those that lead to something private.
pub fn krate(low: &mut Low, krate: u32, out: &mut Vec<Problem>) {
    if low.c.r.private.is_some() {
        low.c.r.follow_imports(krate);
    }
    let r = &low.c.r;
    let Some(all) = &r.private else { return };
    let mut seen = vec![];
    for p in all.iter().filter(|p| p.krate == krate) {
        // A path may be looked at for more than one namespace.
        if seen.contains(&(p.ast, p.node)) {
            continue;
        }
        seen.push((p.ast, p.node));
        let def = r.defs[p.def as usize];
        let what = match def.kind {
            K::Fn => "function",
            K::Mod => "module",
            K::Const => "constant",
            K::Static => "static",
            K::Struct => "struct",
            K::Enum => "enum",
            K::Union => "union",
            K::Trait => "trait",
            K::TypeAlias => "type alias",
            _ => "item",
        };
        let text = format!("{what} `{}` is private", r.s.names.get(def.name));
        out.push(Problem::new("E0603", (p.ast, p.node | ftl_expand::BY_TOKEN), text));
    }
}

impl Check<'_, '_> {
    fn name(&self, name: u32) -> String {
        // Fields of tuples count down from the largest number.
        if name > u32::MAX - 0x10000 { (u32::MAX - name).to_string() } else { self.low.c.r.s.names.get(name).to_string() }
    }

    /// Whether what is written at node `vis` of the item `d` can be seen.
    fn visible(&self, d: u32, vis: u32) -> bool {
        let def = self.low.c.r.defs[d as usize];
        let c = &self.low.c.r;
        // The fields of variants are as visible as their enum.
        def.kind == K::Variant || c.can_see(def.ast, vis, def.within, self.from)
    }

    fn report_field(&mut self, at: (u32, u32), code: &'static str, d: u32, name: u32) {
        let def = self.low.c.r.defs[d as usize];
        let what = if def.kind == K::Union { "union" } else { "struct" };
        let text = format!("field `{}` of {what} `{}` is private", self.name(name), self.name(def.name));
        self.out.push(Problem::new(code, at, text));
    }

    /// Whether all fields of a struct are visible, which its constructor needs.
    fn open(&mut self, d: u32) -> bool {
        let fields = self.low.c.fields(d);
        fields.iter().all(|f| self.visible(d, f.vis))
    }

    fn expr(&mut self, id: Id) {
        let tree = self.tree;
        let at = tree.spans[id as usize];
        let x = &tree.exprs[id as usize];
        // Ranges, loops and `?` are made of fields and calls that nobody has written.
        let written = self.low.c.r.ast(at.0).nodes.get(at.1 as usize).map(|n| n.kind);
        if let Some(d) = used(self.low, x)
            && matches!(written, Some(K::Path | K::Method | K::StructExpr))
            // Not in what a macro or derive made: those of the library may use what the program may not.
            && at.0 == self.low.c.r.defs[self.tree.owner as usize].ast
            && !self.low.c.is_stable(d, self.krate)
            && *self.plain.get_or_insert_with(|| !self.low.c.r.s.has_attribute(self.krate as usize, "feature"))
            && !self.low.c.r.s.inside.values().any(|&b| b == at.0)
        {
            let text = format!("use of unstable library feature for `{}`", self.name(self.low.c.r.defs[d as usize].name));
            self.out.push(Problem::new("E0658", at, text));
        }
        match &x.e {
            E::Field(of, k) if written == Some(K::FieldOf) => {
                let Kind::Adt(d, _) = self.low.c.t.kind(tree.exprs[*of as usize].ty) else { return };
                let fields = self.low.c.fields(d);
                let Some(f) = fields.get(*k as usize) else { return };
                if !self.visible(d, f.vis) && self.is_written(at) {
                    self.report_field(at, "E0616", d, f.name);
                }
            }
            E::Adt(d, given, base) if written == Some(K::StructExpr) && self.low.c.r.defs[*d as usize].kind != K::Variant => {
                let fields = self.low.c.fields(*d);
                for (k, f) in fields.iter().enumerate() {
                    let used = base.is_some() || given.iter().any(|g| g.0 == k as u32);
                    if used && !self.visible(*d, f.vis) && self.is_written(at) {
                        self.report_field(at, "E0451", *d, f.name);
                    }
                }
            }
            E::Fn if matches!(written, Some(K::Path | K::Method)) => {
                if let Kind::FnDef(d, _) = self.low.c.t.kind(x.ty) {
                    self.item(at, d);
                }
            }
            E::Const(d, _) if written == Some(K::Path) => self.item(at, *d),
            _ => {}
        }
    }

    /// A function, constructor or constant that is used as a value.
    fn item(&mut self, at: (u32, u32), d: u32) {
        let def = self.low.c.r.defs[d as usize];
        let ast = self.low.c.r.ast(def.ast);
        if def.kind == K::Struct {
            if !self.open(d) && self.is_written(at) {
                self.constructor(at, at.1, d, "E0423", "initialize");
            }
            return;
        }
        // Only what is in an impl of no trait has a visibility of its own.
        let parent = self.low.c.r.defs[def.parent as usize];
        if !matches!(def.kind, K::Fn | K::Const) || parent.kind != K::Impl {
            return;
        }
        let around = self.low.c.r.ast(parent.ast);
        if around.list(around.nodes[parent.node as usize].a)[1] != 0 {
            return;
        }
        let list = ast.list(ast.nodes[def.node as usize].a);
        if self.visible(d, list[0]) || !self.is_written(at) {
            return;
        }
        let what = if def.kind == K::Const {
            "associated constant"
        } else {
            let first = self.low.c.r.ast(def.ast).list(list[2]).first().copied();
            let takes_self = first.and_then(|p| self.low.c.r.strip(def.ast, p)).is_some_and(|p| ast.nodes[p as usize].kind == K::SelfParam);
            if takes_self { "method" } else { "associated function" }
        };
        let text = format!("{what} `{}` is private", self.name(def.name));
        self.out.push(Problem::new("E0624", at, text));
    }

    /// A tuple struct whose constructor cannot be used: rustc says one thing for a name that is in scope, and
    /// another for one that is reached through a path.
    fn constructor(&mut self, at: (u32, u32), path: u32, d: u32, code: &'static str, what: &str) {
        let ast = self.low.c.r.ast(at.0);
        let n = ast.nodes[path as usize];
        let (code, text) = if n.kind == K::Path && ast.list(n.a).len() > 1 {
            ("E0603", format!("tuple struct constructor `{}` is private", self.name(self.low.c.r.defs[d as usize].name)))
        } else {
            (code, format!("cannot {what} a tuple struct which contains private fields"))
        };
        self.out.push(Problem::new(code, at, text));
    }

    fn pattern(&mut self, p: Pid) {
        let tree = self.tree;
        let P::Adt(d, given) = &tree.pats[p as usize].p else { return };
        if self.low.c.r.defs[*d as usize].kind == K::Variant {
            return;
        }
        let at = tree.pat_spans[p as usize];
        let ast = self.low.c.r.ast(at.0);
        let node = ast.nodes.get(at.1 as usize);
        match node.map(|n| n.kind) {
            Some(K::CallPat) if !self.open(*d) && self.is_written(at) => {
                self.constructor(at, node.map_or(0, |n| n.a), *d, "E0532", "match against");
            }
            Some(K::StructPat) => {
                let fields = self.low.c.fields(*d);
                for &(k, _) in given {
                    if let Some(f) = fields.get(k as usize)
                        && !self.visible(*d, f.vis)
                        && self.is_written(at)
                    {
                        self.report_field(at, "E0451", *d, f.name);
                    }
                }
            }
            _ => {}
        }
    }

    /// Whether it is the crate itself that wrote this, not a macro of another one, which may see more.
    fn is_written(&self, (a, x): (u32, u32)) -> bool {
        let s = self.low.c.r.s;
        let (file, ..) = s.place_of(a, x);
        let def = self.low.c.r.defs[self.tree.owner as usize];
        let (own, ..) = s.place_of(def.ast, def.node);
        file == own
    }
}

/// The item that an expression uses.
fn used(low: &Low, x: &Expr) -> Option<u32> {
    match x.e {
        E::Fn => match low.c.t.kind(x.ty) {
            Kind::FnDef(d, _) => Some(d),
            _ => None,
        },
        E::Const(d, _) | E::Static(d) | E::Adt(d, ..) => Some(d),
        _ => None,
    }
}
