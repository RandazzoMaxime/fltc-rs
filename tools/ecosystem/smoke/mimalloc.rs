#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn main() {
    let threads: Vec<_> = (0..4usize)
        .map(|t| {
            std::thread::spawn(move || {
                let mut kept: Vec<Vec<u8>> = Vec::new();
                for i in 0..30_000usize {
                    let v = vec![(i + t) as u8; 1 + i * 7 % 600];
                    if i % 5 == 0 {
                        kept.push(v);
                    }
                    if kept.len() > 500 {
                        kept.drain(..250);
                    }
                }
                kept
            })
        })
        .collect();
    let all: Vec<Vec<u8>> = threads.into_iter().flat_map(|t| t.join().unwrap()).collect();
    println!("{} {}", all.len(), all.iter().flatten().map(|&b| u64::from(b)).sum::<u64>());
    println!("{}", mimalloc::MiMalloc.version());
}
