use zlib_rs::{DeflateConfig, InflateConfig, ReturnCode, compress_slice, decompress_slice};

fn main() {
    let data: Vec<u8> = (0..300_000u32).map(|i| (i * i % 251) as u8 ^ (i >> 9) as u8).collect();
    for level in [1, 6, 9] {
        let mut packed = vec![0u8; data.len() + 1024];
        let (packed, code) = compress_slice(&mut packed, &data, DeflateConfig::new(level));
        assert_eq!(code, ReturnCode::Ok);
        let mut back = vec![0u8; data.len()];
        let (back, code) = decompress_slice(&mut back, packed, InflateConfig::default());
        let hash = packed.iter().fold(0u64, |a, &b| a.wrapping_mul(31).wrapping_add(u64::from(b)));
        println!("{level} {} {hash} {code:?} {}", packed.len(), back == data);
    }
    println!("{} {}", zlib_rs::crc32::crc32(0, &data), zlib_rs::adler32::adler32(1, &data));
}
