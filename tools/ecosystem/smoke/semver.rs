fn main() {
    let req = semver::VersionReq::parse(">=1.2.3, <2").unwrap();
    for v in ["1.2.2", "1.2.3", "1.10.0-rc.1", "2.0.0", "1.2.x"] {
        match semver::Version::parse(v) {
            Ok(v) => println!("{v} {}", req.matches(&v)),
            Err(e) => println!("{v} {e}"),
        }
    }
}
