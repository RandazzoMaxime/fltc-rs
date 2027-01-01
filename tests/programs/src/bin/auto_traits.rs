//! Implementations that are chosen by `Send`, `Sync`, `Unpin` and the like.
use std::cell::{Cell, RefCell};
use std::marker::{PhantomData, PhantomPinned};
use std::rc::Rc;
use std::sync::{Arc, Mutex, MutexGuard};
struct W<T: ?Sized>(PhantomData<T>);
trait No {
    fn send(&self) -> bool {
        false
    }
    fn sync(&self) -> bool {
        false
    }
    fn unpin(&self) -> bool {
        false
    }
}
impl<T: ?Sized> No for W<T> {}
impl<T: ?Sized + Send> W<T> {
    fn send(&self) -> bool {
        true
    }
}
impl<T: ?Sized + Sync> W<T> {
    fn sync(&self) -> bool {
        true
    }
}
impl<T: ?Sized + Unpin> W<T> {
    fn unpin(&self) -> bool {
        true
    }
}
macro_rules! show { ($($t:ty),* $(,)?) => { $(println!("{}: {} {} {}", stringify!($t), W::<$t>(PhantomData).send(), W::<$t>(PhantomData).sync(), W::<$t>(PhantomData).unpin());)* } }
struct List {
    next: Option<Box<List>>,
    v: u8,
}
struct RcList {
    next: Option<Box<RcList>>,
    v: Rc<u8>,
}
struct Forced(*mut u8);
unsafe impl Send for Forced {}
struct If<T>(*const T);
unsafe impl<T: Sync> Send for If<T> {}
enum En {
    A(u8),
    B { x: Cell<u8> },
}
trait Obj {}
trait SendObj: Send {}
struct Pin_(PhantomPinned);
// As the crate `static_assertions` does it.
macro_rules! not_send {
    ($x:ty) => {
        const _: fn() = || {
            trait Amb<A> {
                fn some_item() {}
            }
            impl<T: ?Sized> Amb<()> for T {}
            struct Invalid;
            impl<T: ?Sized + Send> Amb<Invalid> for T {}
            let _ = <$x as Amb<_>>::some_item;
        };
    };
}
not_send!(Rc<u8>);
not_send!(*const u8);
not_send!(MutexGuard<'static, u8>);
// `Send` of a supertrait may be written on the object type, or left out.
trait Point<W>: SendObj {
    fn number(&self, w: W) -> W;
}
struct Plain<W>(W);
impl<W> Obj for Plain<W> {}
impl<W: Send> SendObj for Plain<W> {}
impl<W: Send + Copy> Point<W> for Plain<W> {
    fn number(&self, _: W) -> W {
        self.0
    }
}
struct Writer<W> {
    point: Box<dyn Point<W> + Send>,
}
fn made<W: 'static + Send + Copy>(boxed: bool, w: W) -> Writer<W> {
    let point: Box<dyn Point<W>> = match boxed {
        true => Some(w).map(Plain).map(Box::new).unwrap(),
        false => Box::new(Plain(w)),
    };
    Writer { point }
}
fn sent(o: &(dyn SendObj + Send)) -> u8 {
    let _ = o;
    1
}
fn main() {
    let writer = made(true, 7u8);
    println!("{}", writer.point.number(0));
    let shared: Arc<dyn Point<u16>> = Arc::new(Plain(300u16));
    let shared: Arc<dyn Point<u16> + Send> = shared;
    println!("{} {}", shared.number(0), Arc::strong_count(&shared));
    let plain: &dyn SendObj = &Plain(0u8);
    println!("{}", sent(plain));
    show!(
        u8,
        String,
        Rc<u8>,
        Arc<u8>,
        Arc<Cell<u8>>,
        Cell<u8>,
        RefCell<String>,
        Mutex<Cell<u8>>,
        Mutex<Rc<u8>>,
        *const u8,
        &'static u8,
        &'static Cell<u8>,
        &'static mut Cell<u8>
    );
    show!(
        List,
        RcList,
        Forced,
        If<u8>,
        If<Cell<u8>>,
        En,
        Box<dyn Obj>,
        Box<dyn Obj + Send>,
        Box<dyn SendObj>,
        dyn Obj + Sync,
        Pin_,
        Box<Pin_>,
        MutexGuard<'static, u8>,
        [Rc<u8>; 2],
        (u8, Cell<u8>),
        fn(Rc<u8>),
        PhantomData<Rc<u8>>,
        Vec<Cell<u8>>,
        std::vec::IntoIter<Rc<u8>>,
        std::thread::JoinHandle<u8>
    );
}
