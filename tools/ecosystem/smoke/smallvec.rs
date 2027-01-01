use smallvec::SmallVec;

fn main() {
    let mut v: SmallVec<[String; 4]> = SmallVec::new();
    for i in 0..10 {
        v.insert(v.len() / 2, format!("n{i}"));
        println!("{} {}", v.len(), v.spilled());
    }
    v.retain(|s| s.ends_with(['1', '3', '5']));
    println!("{v:?}");
    println!("{:?}", v.drain(1..).collect::<Vec<_>>());
}
