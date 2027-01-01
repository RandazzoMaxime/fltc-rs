use image::{ImageBuffer, ImageFormat, Rgb, imageops};
use std::io::Cursor;

fn main() {
    let img = ImageBuffer::from_fn(97, 61, |x, y| Rgb([(x * 3) as u8, (y * 5) as u8, ((x ^ y) * 7) as u8]));
    let small = imageops::resize(&img, 31, 17, imageops::FilterType::Lanczos3);
    let blurred = imageops::blur(&small, 1.5);
    for format in [ImageFormat::Png, ImageFormat::Bmp, ImageFormat::Jpeg] {
        let mut out = Cursor::new(Vec::new());
        blurred.write_to(&mut out, format).unwrap();
        let back = image::load_from_memory(out.get_ref()).unwrap().to_rgb8();
        let sum = back.as_raw().iter().fold(0u64, |a, &b| a.wrapping_mul(31).wrapping_add(b as u64));
        println!("{format:?} {} {sum}", out.get_ref().len());
    }
}
