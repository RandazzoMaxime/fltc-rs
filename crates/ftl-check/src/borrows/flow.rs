//! A body as a graph of simple steps on places.

use ftl_types::ty::Ty;

use crate::At;

/// Index into `Flow::locals`; 0 is the result.
pub type L = u32;
/// Index into `Flow::blocks`; 0 is the first.
pub type B = u32;

pub struct Flow {
    /// The function, constant or static.
    pub owner: u32,
    /// The closure or `async` block that this is, by its number in `Cx::closures`.
    pub closure: Option<u32>,
    pub locals: Vec<Local>,
    /// How many of `locals` after the result are parameters. In a closure, the first one is the closure itself.
    pub params: u32,
    pub blocks: Vec<Block>,
    /// For a closure or `async` block: how it is called, and what each of its fields was made from.
    pub kind: Kind,
    pub upvars: Vec<Upvar>,
}

/// How the body uses what it captured. The first parameter of a `Fn` closure is `&Closure`, of a `FnMut` one `&mut
/// Closure`, and of a `FnOnce` one the closure itself. A function is `FnOnce`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Fn,
    FnMut,
    FnOnce,
}

/// A field of a closure. Its place in the body is `(*_1).k` or `_1.k`, followed by `Deref` if it is captured by
/// reference.
#[derive(Clone, Copy, Debug)]
pub struct Upvar {
    /// Whether the captured place could be changed where the closure is made.
    pub mutable: bool,
    pub by_ref: bool,
    /// Where the variable was declared.
    pub at: At,
}

pub struct Local {
    pub ty: Ty,
    pub what: What,
    pub at: At,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum What {
    Result,
    /// A variable by its number in the resolver, and whether it is `mut`.
    Var(u32, bool),
    /// A parameter that has no name of its own.
    Param,
    Temp,
}

#[derive(Default)]
pub struct Block {
    pub steps: Vec<(Step, At)>,
    /// `None` only while the graph is built.
    pub end: Option<(End, At)>,
    /// Whether it is only reached when something panics.
    pub unwinds: bool,
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct Place {
    pub local: L,
    pub path: Vec<Part>,
}
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Part {
    /// A field of a struct, tuple, union or closure, or of the variant before it.
    Field(u32),
    /// What follows is in this variant.
    Variant(u32),
    /// Behind a reference, a pointer or a `Box`.
    Deref,
    /// Some element; which one is not known.
    Index,
    /// An element of a pattern: its number, and whether that counts from the end, where 1 is the last.
    Element(u32, bool),
    /// The middle of a slice pattern: how many are left out before and after.
    Rest(u32, u32),
}

#[derive(Clone, Debug)]
pub enum Op {
    Copy(Place),
    Move(Place),
    /// Anything that is no place, with its type.
    Constant(Ty),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Borrow {
    Shared,
    /// Whether it is one that starts when it is first used: the receiver of a method, and the left side of `+=`.
    Mut {
        two_phase: bool,
    },
    /// How a closure captures a place that it changes through a reference which is not `mut` itself.
    Unique,
    /// Of what a `match` looks at, while guards run.
    Fake,
}

#[derive(Clone, Debug)]
pub enum Value {
    Use(Op),
    Ref(Borrow, Place),
    /// `&raw`, with whether it is `mut`.
    Raw(bool, Place),
    /// A struct, variant, tuple, array or closure: the number of each field.
    Made(Ty, Vec<(u32, Op)>),
    /// A cast or a coercion to this type.
    Cast(Op, Ty),
    /// Numbers and the like, which hold no reference to what they are made from.
    Computed(Vec<Op>),
    /// Which variant is there, or how long a slice is.
    Look(Place),
}

#[derive(Clone, Debug)]
pub enum Step {
    Assign(Place, Value),
    /// The variable or temporary exists from here on, without a value.
    Live(L),
    /// It is gone. What is borrowed from it may not be used any more.
    Dead(L),
    /// A pattern or `let _ = x` looks at the place without using it.
    Touch(Place),
}

#[derive(Clone, Debug)]
pub enum End {
    Goto(B),
    /// One of these; all may be reached.
    Branch(Option<Op>, Vec<B>),
    /// Calls what has this type or is in this place, with the result, and where it goes on if it returns.
    Call {
        callee: Callee,
        args: Vec<Op>,
        to: Place,
        next: Option<B>,
    },
    /// Runs the destructor of what is still in the place.
    Drop(Place, B),
    Return,
    /// `.await` and `yield`.
    Suspend(B),
    Unreachable,
}
#[derive(Clone, Debug)]
pub enum Callee {
    /// `Kind::FnDef`, with all of its arguments.
    Known(Ty),
    /// A function pointer, a closure or anything else that is a value.
    Value(Op),
}
