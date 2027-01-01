fn main() {
    let text = "title = \"x\"\n[server]\nports = [80, 443]\nwhen = 2027-01-02T03:04:05Z\n[[item]]\nn = 1.5\n";
    let v: toml::Table = toml::from_str(text).unwrap();
    println!("{v:?}");
    println!("{}", toml::to_string_pretty(&v).unwrap());
    println!("{}", toml::from_str::<toml::Table>("a = ").unwrap_err());
}
