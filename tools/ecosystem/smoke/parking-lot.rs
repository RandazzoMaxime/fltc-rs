use parking_lot::{Condvar, Mutex, RwLock};
use std::sync::Arc;

fn main() {
    let total = Arc::new((Mutex::new(0u64), Condvar::new()));
    let log = Arc::new(RwLock::new(Vec::new()));
    let threads: Vec<_> = (0..4)
        .map(|t| {
            let (total, log) = (total.clone(), log.clone());
            std::thread::spawn(move || {
                for i in 0..1000 {
                    *total.0.lock() += i;
                }
                log.write().push(t);
                total.1.notify_all();
            })
        })
        .collect();
    let mut guard = total.0.lock();
    while log.read().len() < 4 {
        total.1.wait_for(&mut guard, std::time::Duration::from_millis(10));
    }
    println!("{}", *guard);
    drop(guard);
    threads.into_iter().for_each(|t| t.join().unwrap());
    let mut log = log.read().clone();
    log.sort();
    println!("{log:?}");
}
