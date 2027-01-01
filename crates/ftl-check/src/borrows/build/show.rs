//! A graph as text, for work on the checker (`FTL_LINT_FLOW=name`).

use std::fmt::Write;

use super::super::flow::{Callee, End, Flow, Op, Part, Place, Step, Value};

fn place(p: &Place) -> String {
    let mut s = format!("_{}", p.local);
    for part in &p.path {
        match part {
            Part::Field(k) => write!(s, ".{k}").unwrap(),
            Part::Variant(v) => write!(s, ".v{v}").unwrap(),
            Part::Deref => s = format!("(*{s})"),
            Part::Index => s += "[_]",
            Part::Element(k, end) => write!(s, "[{}{k}]", if *end { "-" } else { "" }).unwrap(),
            Part::Rest(a, b) => write!(s, "[{a}..-{b}]").unwrap(),
        }
    }
    s
}

fn op(o: &Op) -> String {
    match o {
        Op::Copy(p) => place(p),
        Op::Move(p) => format!("move {}", place(p)),
        Op::Constant(_) => "const".into(),
    }
}

fn ops(l: &[Op]) -> String {
    l.iter().map(op).collect::<Vec<_>>().join(", ")
}

fn value(v: &Value) -> String {
    match v {
        Value::Use(o) => op(o),
        Value::Ref(b, p) => format!("&{b:?} {}", place(p)),
        Value::Raw(m, p) => format!("&raw {m} {}", place(p)),
        Value::Made(_, l) => format!("made({})", l.iter().map(|x| op(&x.1)).collect::<Vec<_>>().join(", ")),
        Value::Cast(o, _) => format!("cast {}", op(o)),
        Value::Computed(l) => format!("computed({})", ops(l)),
        Value::Look(p) => format!("look {}", place(p)),
    }
}

pub fn show(f: &Flow) -> String {
    let mut s = format!("closure {:?} ({:?}), {} parameters\n", f.closure, f.kind, f.params);
    for (k, l) in f.locals.iter().enumerate() {
        writeln!(s, "  let _{k}: {:?}", l.what).unwrap();
    }
    for (k, b) in f.blocks.iter().enumerate() {
        writeln!(s, "bb{k}:").unwrap();
        for (step, _) in &b.steps {
            let line = match step {
                Step::Assign(p, v) => format!("{} = {}", place(p), value(v)),
                Step::Live(l) => format!("live _{l}"),
                Step::Dead(l) => format!("dead _{l}"),
                Step::Touch(p) => format!("touch {}", place(p)),
            };
            writeln!(s, "  {line}").unwrap();
        }
        let end = match &b.end {
            None => "-".into(),
            Some((e, _)) => match e {
                End::Goto(b) => format!("goto bb{b}"),
                End::Branch(on, to) => format!("branch {} {to:?}", on.as_ref().map(op).unwrap_or_default()),
                End::Call { callee, args, to, next } => {
                    let f = match callee {
                        Callee::Known(_) => "fn".into(),
                        Callee::Value(o) => op(o),
                    };
                    format!("{} = {f}({}) -> {next:?}", place(to), ops(args))
                }
                End::Drop(p, b) => format!("drop {} -> bb{b}", place(p)),
                End::Return => "return".into(),
                End::Suspend(b) => format!("suspend -> bb{b}"),
                End::Unreachable => "unreachable".into(),
            },
        };
        writeln!(s, "  {end}").unwrap();
    }
    s
}
