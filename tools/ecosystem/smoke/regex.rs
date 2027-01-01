fn main() {
    let re = regex::Regex::new(r"(?P<y>\d{4})-(\d\d)-(\d\d)").unwrap();
    for c in re.captures_iter("du 2026-12-31 au 2027-01-02, puis 99-1-1") {
        println!("{} {} {}", &c["y"], &c[2], &c[3]);
    }
    let words = regex::Regex::new(r"(?i)\b\p{L}+\b").unwrap();
    println!("{}", words.find_iter("Été à 10h, ça va").count());
    println!("{}", re.replace_all("2027-01-02", "$3/$2/$y"));
}
