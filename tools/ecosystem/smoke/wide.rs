use wide::{f32x8, i32x4, u64x4};

fn main() {
    let a = f32x8::from([1.0, -2.0, 3.5, 4.0, -5.25, 6.0, 7.0, 8.0]);
    let b = f32x8::splat(1.5);
    println!("{:?}", (a * b + a.abs().sqrt()).to_array());
    println!("{:?} {}", a.max(b).to_array(), a.reduce_add());
    let c = i32x4::from([i32::MAX, -7, 9, 100]);
    println!("{:?} {:?}", (c + i32x4::splat(1)).to_array(), (c * c).to_array());
    let d = u64x4::from([1, 2, 3, u64::MAX]);
    println!("{:?}", (d ^ u64x4::splat(0xff)).to_array());
}
