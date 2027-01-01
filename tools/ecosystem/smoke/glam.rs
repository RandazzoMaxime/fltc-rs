use glam::{Mat4, Quat, Vec3, Vec4};

fn main() {
    let m = Mat4::from_scale_rotation_translation(Vec3::new(1.0, 2.0, 3.0), Quat::from_rotation_y(0.7), Vec3::X);
    let p = m * Vec4::new(1.0, 1.0, 1.0, 1.0);
    println!("{p:.5}");
    println!("{:.5}", m.inverse() * p);
    println!("{:.5} {:.5}", Vec3::new(1.0, 2.0, 3.0).cross(Vec3::Z).normalize(), m.determinant());
}
