use hashbrown::{HashMap, HashSet};

fn main() {
    let mut m: HashMap<String, usize> = HashMap::new();
    for i in 0..5000 {
        *m.entry(format!("k{}", i % 777)).or_insert(0) += i;
    }
    for i in 0..400 {
        m.remove(&format!("k{i}"));
    }
    let mut all: Vec<_> = m.into_iter().collect();
    all.sort();
    println!("{} {:?}", all.len(), &all[..3]);
    let a: HashSet<u32> = (0..100).collect();
    let b: HashSet<u32> = (50..150).collect();
    println!("{}", a.intersection(&b).sum::<u32>());
}
