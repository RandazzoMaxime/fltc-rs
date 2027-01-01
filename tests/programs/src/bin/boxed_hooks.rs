//! Closures that give closures, in boxes.

type Hook = Box<dyn Send + Fn(&u32) -> Box<dyn Send + FnOnce()>>;
/// What a box of this takes is told by the trait above it.
trait Handler: Fn(u32) -> String + Send + 'static {}
impl<T: Fn(u32) -> String + Send + 'static> Handler for T {}
fn handler(name: String) -> impl Handler {
    move |n| format!("{name} {}", n.to_string())
}
struct S {
    hook: Hook,
    n: Option<u8>,
}
fn add<F, G>(hook: F) -> Box<S>
where
    F: 'static + Send + Fn(&u32) -> G,
    G: 'static + Send + FnOnce(),
{
    Box::new(S {
        hook: Box::new(move |t| Box::new(hook(t))),
        n: None,
    })
}
fn main() {
    let s = add(|x| {
        let y = *x;
        move || println!("hook {y}")
    });
    (s.hook)(&7)();
    println!("{:?}", s.n);
    let names = std::sync::Arc::new(String::from("handler"));
    let h: std::sync::Arc<dyn Handler> = std::sync::Arc::new({
        let names = names.clone();
        move |n| format!("{names} {}", n.to_string())
    });
    println!("{} {}", h(1), handler("opaque".into())(2));
}
