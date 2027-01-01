#[derive(Debug, thiserror::Error)]
enum Error {
    #[error("not found: {0}")]
    NotFound(String),
    #[error("bad number at {line}")]
    Parse {
        line: usize,
        #[source]
        source: std::num::ParseIntError,
    },
}

fn main() {
    let all = [
        Error::NotFound("x".into()),
        Error::Parse { line: 3, source: "a".parse::<i32>().unwrap_err() },
    ];
    for e in all {
        println!("{e} / {:?}", std::error::Error::source(&e).map(ToString::to_string));
    }
}
