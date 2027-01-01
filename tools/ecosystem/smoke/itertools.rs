use itertools::Itertools;

fn main() {
    println!("{}", (1..6).map(|x| x * x).join("-"));
    for (k, g) in &[1, 1, 2, 3, 3, 3].into_iter().chunk_by(|x| *x) {
        println!("{k}:{}", g.count());
    }
    println!("{:?}", "abcd".chars().combinations(3).collect::<Vec<_>>());
    println!("{:?}", [3, 1, 2].iter().permutations(2).collect::<Vec<_>>());
    println!("{:?}", (0..20).tuples::<(_, _, _)>().map(|t| t.0 + t.2).sorted().rev().collect_vec());
}
