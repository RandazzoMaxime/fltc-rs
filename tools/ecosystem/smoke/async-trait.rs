use std::future::Future;
use std::pin::pin;
use std::task::{Context, Poll, Waker};

#[async_trait::async_trait]
trait Shape {
    async fn area(&self) -> u64;
    async fn twice(&self) -> u64 {
        2 * self.area().await
    }
}

struct Square(u64);

#[async_trait::async_trait]
impl Shape for Square {
    async fn area(&self) -> u64 {
        self.0 * self.0
    }
}

fn block_on<F: Future>(f: F) -> F::Output {
    let mut f = pin!(f);
    let mut cx = Context::from_waker(Waker::noop());
    loop {
        if let Poll::Ready(x) = f.as_mut().poll(&mut cx) {
            return x;
        }
    }
}

fn main() {
    let all: Vec<Box<dyn Shape + Send + Sync>> = vec![Box::new(Square(3)), Box::new(Square(4))];
    for s in &all {
        println!("{}", block_on(s.twice()));
    }
}
