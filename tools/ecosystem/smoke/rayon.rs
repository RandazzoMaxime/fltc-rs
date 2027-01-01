use rayon::prelude::*;

fn main() {
    let v: Vec<u64> = (0..200_000).into_par_iter().map(|x| x * x % 1009).collect();
    println!("{}", v.par_iter().sum::<u64>());
    println!("{:?}", v.par_iter().position_first(|x| *x == 500));
    let mut s = v.clone();
    s.par_sort_unstable();
    println!("{:?}", &s[s.len() - 3..]);
    let (a, b) = rayon::join(|| s.iter().count(), || v.par_chunks(1000).count());
    println!("{a} {b}");
}
