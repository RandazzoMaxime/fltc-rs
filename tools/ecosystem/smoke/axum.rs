use axum::{Router, extract::Path, routing::get};
use std::io::{Read, Write};

#[tokio::main]
async fn main() {
    let app = Router::new().route("/square/{n}", get(|Path(n): Path<u64>| async move { format!("{}", n * n) }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let client = tokio::task::spawn_blocking(move || {
        for path in ["/square/12", "/square/x", "/nope"] {
            let mut s = std::net::TcpStream::connect(address).unwrap();
            write!(s, "GET {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n").unwrap();
            let mut out = std::string::String::new();
            s.read_to_string(&mut out).unwrap();
            let (head, body) = out.split_once("\r\n\r\n").unwrap();
            println!("{} {body}", head.lines().next().unwrap());
        }
    });
    client.await.unwrap();
}
