use rand::rngs::StdRng;
use rand::seq::SliceRandom;
use rand::{RngExt, SeedableRng};

fn main() {
    let mut rng = StdRng::seed_from_u64(42);
    for _ in 0..4 {
        println!("{} {:.6}", rng.random_range(0..1000u32), rng.random::<f64>());
    }
    let mut v: Vec<u8> = (0..20).collect();
    v.shuffle(&mut rng);
    println!("{v:?}");
}
