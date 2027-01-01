use heapless::{Deque, String, Vec, index_map::FnvIndexMap};
use std::fmt::Write;

fn main() {
    let mut v: Vec<u32, 8> = Vec::new();
    for i in 0..10 {
        println!("{:?}", v.push(i * 7 % 10));
    }
    v.sort_unstable();
    println!("{v:?}");
    let mut s: String<32> = String::new();
    write!(s, "len={}", v.len()).unwrap();
    println!("{s}");
    let mut d: Deque<u8, 4> = Deque::new();
    d.push_back(1).unwrap();
    d.push_front(2).unwrap();
    println!("{:?} {:?}", d.pop_back(), d.pop_back());
    let mut m: FnvIndexMap<&str, u8, 4> = FnvIndexMap::new();
    for k in ["a", "b", "a"] {
        *m.entry(k).or_insert(0).unwrap() += 1;
    }
    println!("{m:?}");
}
