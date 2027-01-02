use dashmap::{DashMap, DashSet};
use std::sync::Arc;

fn main() {
    let map = Arc::new(DashMap::<u64, u64>::new());
    let set = Arc::new(DashSet::new());
    let threads: Vec<_> = (0..4u64)
        .map(|t| {
            let (map, set) = (map.clone(), set.clone());
            std::thread::spawn(move || {
                for i in 0..20_000u64 {
                    *map.entry(i % 977).or_insert(0) += i + t;
                    set.insert(i % 131 * (t % 2 + 1));
                }
            })
        })
        .collect();
    threads.into_iter().for_each(|t| t.join().unwrap());
    map.retain(|k, _| k % 3 == 0);
    println!("{} {}", map.len(), map.iter().map(|e| *e.value()).sum::<u64>());
    println!("{} {:?}", set.len(), map.get(&3).map(|v| *v));
}
