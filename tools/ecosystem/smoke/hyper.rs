use http_body_util::Full;
use hyper::body::Bytes;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Request, Response};
use std::convert::Infallible;
use std::io::{Read, Write};

#[path = "../benches/support/mod.rs"]
mod support;
use support::TokioIo;

async fn hello(r: Request<hyper::body::Incoming>) -> Result<Response<Full<Bytes>>, Infallible> {
    let body = format!("{} {}", r.method(), r.uri().path());
    Ok(Response::builder().header("date", "x").body(Full::new(Bytes::from(body))).unwrap())
}

#[tokio::main]
async fn main() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            let io = TokioIo::new(stream);
            tokio::spawn(http1::Builder::new().serve_connection(io, service_fn(hello)));
        }
    });
    let client = tokio::task::spawn_blocking(move || {
        for path in ["/a", "/b/c?d=1"] {
            let mut s = std::net::TcpStream::connect(address).unwrap();
            write!(s, "GET {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n").unwrap();
            let mut out = String::new();
            s.read_to_string(&mut out).unwrap();
            println!("{}", out.replace('\r', ""));
        }
    });
    client.await.unwrap();
}
