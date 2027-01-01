//! How many generic arguments a path gives: E0107, and constraints where no trait stands (E0229).

use ftl_lower::Low;
use ftl_resolve::{Res, To};
use ftl_syntax::Kind as K;

use crate::Problem;

/// Looks at every path of a crate that has arguments.
pub fn krate(low: &mut Low, krate: u32, out: &mut Vec<Problem>) {
    for a in low.c.r.s.crates[krate as usize].asts.clone() {
        tree(low, a, 0, out);
    }
}

/// The same for one tree, from a node on.
pub fn tree(low: &mut Low, a: u32, from: usize, out: &mut Vec<Problem>) {
    let r = &low.c.r;
    let s = r.s;
    {
        let ast = &s.asts[a as usize];
        for (x, n) in ast.nodes.iter().enumerate().skip(from) {
            if n.kind != K::Path {
                continue;
            }
            let segments = ast.list(n.a);
            if segments.iter().all(|&g| ast.nodes[g as usize].a == 0) {
                continue;
            }
            let meaning = r.at(a, x as u32);
            let To::Def(d) = meaning.to() else { continue };
            if meaning == Res::NONE || meaning.rest() >= segments.len() {
                continue;
            }
            let segment = ast.nodes[segments[segments.len() - 1 - meaning.rest()] as usize];
            let mut def = r.defs[d as usize];
            // `Option::<u8>::None` or `Option::None::<u8>`
            if def.kind == K::Variant {
                def = r.defs[def.parent as usize];
            }
            // What is in a trait or impl counts the arguments of that, too.
            let inside = matches!(r.defs[def.parent as usize].kind, K::Trait | K::Impl);
            let what = match def.kind {
                K::Struct => "struct",
                K::Enum => "enum",
                K::Union => "union",
                K::Trait => "trait",
                K::TypeAlias => "type alias",
                K::Fn => "function",
                _ => continue,
            };
            // `Fn(u8) -> u8`
            let sugar = segment.b != 0 || ast.tokens.kind.get(segment.tok as usize + 1) == Some(&b'(');
            if inside || sugar || segment.a == 0 {
                continue;
            }
            let (mut lifetimes, mut given, mut constraints) = (0, 0, 0);
            for &g in ast.list(segment.a) {
                match ast.nodes[g as usize].kind {
                    K::Lifetime => lifetimes += 1,
                    K::Assoc => constraints += 1,
                    _ => given += 1,
                }
            }
            let at = (u32::MAX, s.token_at(a, segment.tok));
            if constraints > 0 && def.kind != K::Trait {
                out.push(Problem::new("E0229", at, "associated item constraints are not allowed here"));
            }
            // The parameters as they are written.
            let of = &s.asts[def.ast as usize];
            let generics = of.list(of.nodes[def.node as usize].a)[1];
            let (mut named, mut params, mut needed) = (0, 0, 0);
            if generics != 0 {
                for &p in of.list(of.nodes[generics as usize].a) {
                    let Some(p) = r.strip(def.ast, p) else { continue };
                    let p = of.nodes[p as usize];
                    match p.kind {
                        K::LifetimeParam => named += 1,
                        K::TypeParam | K::ConstParam => {
                            params += 1;
                            needed += (p.b == 0) as usize;
                        }
                        _ => {}
                    }
                }
            }
            let (sort, taken, supplied) = if given > params || given < needed && given > 0 {
                ("generic", if given > params { params } else { needed }, given)
            } else if lifetimes > 0 && lifetimes != named && def.kind != K::Fn {
                ("lifetime", named, lifetimes)
            } else {
                continue;
            };
            let s = |n: usize| if n == 1 { "" } else { "s" };
            let text = format!("{what} takes {taken} {sort} argument{} but {supplied} {sort} argument{} were supplied", s(taken), s(supplied));
            out.push(Problem::new("E0107", at, text));
        }
    }
}
