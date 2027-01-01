use crossbeam::channel::{bounded, unbounded};

fn main() {
    let (tx, rx) = bounded::<u64>(8);
    let (done_tx, done_rx) = unbounded();
    crossbeam::scope(|s| {
        for _ in 0..4 {
            let (rx, done) = (rx.clone(), done_tx.clone());
            s.spawn(move |_| done.send(rx.iter().map(|x| x * 3).sum::<u64>()).unwrap());
        }
        for i in 0..10_000 {
            tx.send(i).unwrap();
        }
        drop(tx);
    })
    .unwrap();
    drop(done_tx);
    println!("{}", done_rx.iter().sum::<u64>());
}
