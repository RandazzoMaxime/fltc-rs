fn main() {
    let data: Vec<u8> = (0..200_000u32).map(|i| (i * i % 251) as u8).collect();
    for level in [1, 9, 19] {
        let packed = zstd::stream::encode_all(&data[..], level).unwrap();
        let back = zstd::stream::decode_all(&packed[..]).unwrap();
        println!("{level} {} {}", packed.len(), back == data);
    }
    println!("{}", zstd::stream::decode_all(&b"pas du zstd"[..]).unwrap_err());
}
