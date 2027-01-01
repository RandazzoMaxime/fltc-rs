fn main() {
    let mut buffer = itoa::Buffer::new();
    for n in [0i64, 7, -42, 1_234_567_890, i64::MIN, i64::MAX] {
        println!("{}", buffer.format(n));
    }
    println!("{}", buffer.format(u128::MAX));
}
