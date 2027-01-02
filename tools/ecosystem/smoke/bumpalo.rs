use bumpalo::Bump;
use bumpalo::collections::{String, Vec};

struct Node<'a> {
    value: u64,
    next: Option<&'a Node<'a>>,
}

fn main() {
    let arena = Bump::new();
    let mut head = None;
    for i in 0..10_000u64 {
        head = Some(&*arena.alloc(Node { value: i, next: head }));
    }
    let mut sum = 0;
    while let Some(n) = head {
        sum += n.value;
        head = n.next;
    }
    println!("{sum}");
    let mut v = Vec::new_in(&arena);
    v.extend((0..50).map(|i| i * i % 17));
    v.sort_unstable();
    v.dedup();
    let mut s = String::new_in(&arena);
    for x in &v {
        s.push_str(&bumpalo::format!(in &arena, "{};", x));
    }
    println!("{v:?} {s} {}", arena.alloc_str("end"));
}
