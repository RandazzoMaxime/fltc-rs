fn main() {
    let base = url::Url::parse("https://user@exemple.org:8080/a/b/c?q=1&é=2#fin").unwrap();
    println!("{base} {:?} {} {:?}", base.host_str(), base.path(), base.port());
    for r in ["d", "../e?x=a b", "//other.example/f", "http://[::1]/", "mailto:x@y"] {
        println!("{}", base.join(r).unwrap());
    }
    println!("{:?}", base.query_pairs().collect::<Vec<_>>());
    println!("{:?}", url::Url::parse("http://[oops").map_err(|e| e.to_string()));
}
