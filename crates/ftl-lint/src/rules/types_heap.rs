//! The types of the standard library that hold another with no need.

use ftl_syntax::Kind as K;
use ftl_syntax::ast::Id;

use super::types_boxed::{BOX_COLLECTION, LINKEDLIST, OPTION_OPTION, OWNED_COW, Place, RC_BUFFER, RC_MUTEX, REDUNDANT, VEC_BOX, arguments, first, name_of, named, size, sized};
use crate::{Cx, Lint, NOWHERE, Rule, syntax};

pub static RULES: &[Rule] = &[];

/// The lints on a type of the standard library that holds another.
pub(super) fn heap(cx: &mut Cx, at: Place, x: Id) -> bool {
    let a = at.ast;
    let ast = cx.ast(a);
    let Some((outer, _)) = named(cx, a, x) else { return false };
    let inner = first(cx, a, x);
    let text = |cx: &Cx, x: Id| syntax::snippet(cx.low.c.r.s, a, x).to_string();
    let inner_name = inner.map_or("", |i| name_of(cx, a, i));
    let mut triggered = false;
    let mut emit = |cx: &mut Cx, lint: &'static Lint, message: String, notes: Vec<(crate::At, String)>| {
        triggered = true;
        cx.emit_in(at.d, lint, (a, x), message, notes);
    };
    let collection = matches!(inner_name, "String" | "HashMap" | "Vec" | "HashSet" | "VecDeque" | "LinkedList" | "BTreeMap" | "BTreeSet" | "BinaryHeap");
    if outer == "Box" && collection {
        let content = if inner_name == "String" { inner_name.to_string() } else { format!("{inner_name}<..>") };
        let help = format!("help: `{content}` is already on the heap, `Box<{content}>` makes an extra allocation");
        emit(cx, &BOX_COLLECTION, format!("you seem to be trying to use `Box<{content}>`. Consider using just `{content}`"), vec![(NOWHERE, help)]);
    }
    let pointer = matches!(outer, "Box" | "Rc" | "Arc");
    if pointer && let Some(i) = inner {
        let kind = ast.nodes[i as usize].kind;
        if matches!(kind, K::Ref | K::RefMut) {
            let t = text(cx, i);
            let notes = vec![(NOWHERE, format!("help: try: `{t}`")), (NOWHERE, format!("note: `{t}` is already a pointer, `{outer}<{t}>` allocates a pointer on the heap"))];
            emit(cx, &REDUNDANT, format!("usage of `{outer}<{t}>`"), notes);
        } else if matches!(inner_name, "Box" | "Rc" | "Arc")
            && let Some(held) = first(cx, a, i)
            && sized(cx, a, held)
        {
            let t = text(cx, held);
            let mut notes = vec![(NOWHERE, format!("note: `{inner_name}<{t}>` is already on the heap, `{outer}<{inner_name}<{t}>>` makes an extra allocation"))];
            notes.push(if inner_name == outer {
                (NOWHERE, format!("help: try: `{outer}<{t}>`"))
            } else {
                (NOWHERE, format!("help: consider using just `{outer}<{t}>` or `{inner_name}<{t}>`"))
            });
            emit(cx, &REDUNDANT, format!("usage of `{outer}<{inner_name}<{t}>>`"), notes);
        }
    }
    if matches!(outer, "Rc" | "Arc")
        && let Some(i) = inner
    {
        let buffer = match inner_name {
            "OsString" => Some("std::ffi::OsStr".to_string()),
            "PathBuf" => Some("std::path::Path".to_string()),
            "String" => Some("str".to_string()),
            "Vec" => first(cx, a, i).map(|t| format!("[{}]", text(cx, t))),
            _ => None,
        };
        if let Some(instead) = buffer {
            emit(cx, &RC_BUFFER, format!("usage of `{outer}<T>` when `T` is a buffer type"), vec![(NOWHERE, format!("help: try: `{instead}`"))]);
        }
    }
    if outer == "Vec"
        && let Some(i) = inner
        && inner_name == "Box"
        && arguments(cx, a, x, true).len() == 1
        && let Some(held) = first(cx, a, i)
        && arguments(cx, a, i, true).len() == 1
        && size(cx, a, held).is_some_and(|s| s < cx.settings.vec_box_size)
    {
        let help = format!("help: try: `Vec<{}>`", text(cx, held));
        emit(cx, &VEC_BOX, "`Vec<T>` is already on the heap, the boxing is unnecessary".into(), vec![(NOWHERE, help)]);
    }
    if outer == "Option" && inner_name == "Option" {
        let t = inner.map(|i| text(cx, i)).unwrap_or_default();
        let help = format!("help: consider using `{t}`, or a custom enum if you need to distinguish all 3 cases");
        emit(cx, &OPTION_OPTION, "use of `Option<Option<T>>`".into(), vec![(NOWHERE, help)]);
    }
    if outer == "LinkedList" {
        let help = "help: a `VecDeque` might work".to_string();
        emit(cx, &LINKEDLIST, "you seem to be using a `LinkedList`! Perhaps you meant some other data structure?".into(), vec![(NOWHERE, help)]);
    }
    if outer == "Rc" && inner_name == "Mutex" {
        let help = "help: consider using `Rc<RefCell<_>>` or `Arc<Mutex<_>>` instead".to_string();
        emit(cx, &RC_MUTEX, "usage of `Rc<Mutex<_>>`".into(), vec![(NOWHERE, help)]);
    }
    triggered |= owned_cow(cx, at, x);
    triggered
}

pub(super) fn owned_cow(cx: &mut Cx, at: Place, x: Id) -> bool {
    let a = at.ast;
    if name_of(cx, a, x) != "Cow" {
        return false;
    }
    let ast = cx.ast(a);
    let Some(held) = first(cx, a, x) else { return false };
    let instead = match name_of(cx, a, held) {
        "String" => "str".to_string(),
        "Vec" => match first(cx, a, held) {
            Some(t) => format!("[{}]", syntax::snippet(cx.low.c.r.s, a, t)),
            None => return false,
        },
        "CString" => "std::ffi::CStr".into(),
        "OsString" => "std::ffi::OsStr".into(),
        "PathBuf" => "std::path::Path".into(),
        _ => return false,
    };
    let _ = ast;
    cx.emit_in(at.d, &OWNED_COW, (a, held), "needlessly owned Cow type", vec![(NOWHERE, format!("help: use: `{instead}`"))]);
    true
}
