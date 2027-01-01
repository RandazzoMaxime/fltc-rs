fn main() {
    let text = "le compilateur compile le compilateur".repeat(40);
    let t = text.as_bytes();
    println!("{:?}", memchr::memchr(b'p', t));
    println!("{}", memchr::memchr_iter(b'e', t).count());
    println!("{:?}", memchr::memrchr3(b'a', b'o', b'z', t));
    println!("{:?}", memchr::memmem::find_iter(t, "compil").take(5).collect::<Vec<_>>());
}
