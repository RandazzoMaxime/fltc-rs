use ultraviolet::{Mat4, Rotor3, Vec3, Vec3x4, Vec4, f32x4};

fn main() {
    let r = Rotor3::from_rotation_xz(0.7);
    let mut v = Vec3::new(1.0, 2.0, 3.0);
    r.rotate_vec(&mut v);
    println!("{v:?}");
    let m = Mat4::from_translation(Vec3::new(1.0, -1.0, 2.0)) * r.into_matrix().into_homogeneous();
    println!("{:?}", m * Vec4::new(1.0, 1.0, 1.0, 1.0));
    println!("{:?}", m.inversed().determinant());
    let wide = Vec3x4::new(f32x4::from([1.0, 2.0, 3.0, 4.0]), f32x4::splat(1.0), f32x4::ZERO);
    println!("{:?}", wide.normalized().dot(Vec3x4::splat(v)));
}
