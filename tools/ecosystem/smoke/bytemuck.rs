fn main() {
    let words: [u32; 3] = [0x04030201, 0xdeadbeef, 7];
    let bytes: &[u8] = bytemuck::cast_slice(&words);
    println!("{bytes:?}");
    let back: &[u16] = bytemuck::cast_slice(bytes);
    println!("{back:?}");
    println!("{:?}", bytemuck::try_cast_slice::<u8, u32>(&bytes[1..5]));
    println!("{}", bytemuck::bytes_of(&1.5f32).len());
}
