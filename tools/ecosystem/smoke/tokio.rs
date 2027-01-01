use std::time::Duration;
use tokio::sync::mpsc;

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() {
    let (tx, mut rx) = mpsc::channel(4);
    let tasks: Vec<_> = (0..20u64)
        .map(|i| {
            let tx = tx.clone();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(i % 3)).await;
                tx.send(i * i).await.unwrap();
            })
        })
        .collect();
    drop(tx);
    let mut sum = 0;
    while let Some(x) = rx.recv().await {
        sum += x;
    }
    for t in tasks {
        t.await.unwrap();
    }
    println!("{sum}");
}
