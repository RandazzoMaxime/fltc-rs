use flate2::Compression;
use flate2::read::{GzDecoder, ZlibDecoder};
use flate2::write::{GzEncoder, ZlibEncoder};
use std::io::{Read, Write};

fn main() {
    let data: Vec<u8> = (0..100_000u32).map(|i| (i * i % 251) as u8).collect();
    for level in [1, 6, 9] {
        let mut gz = GzEncoder::new(Vec::new(), Compression::new(level));
        gz.write_all(&data).unwrap();
        let gz = gz.finish().unwrap();
        let mut zl = ZlibEncoder::new(Vec::new(), Compression::new(level));
        zl.write_all(&data).unwrap();
        let zl = zl.finish().unwrap();
        let mut a = Vec::new();
        GzDecoder::new(&gz[..]).read_to_end(&mut a).unwrap();
        let mut b = Vec::new();
        ZlibDecoder::new(&zl[..]).read_to_end(&mut b).unwrap();
        println!("{level} {} {} {}", gz.len(), zl.len(), a == data && b == data);
    }
}
