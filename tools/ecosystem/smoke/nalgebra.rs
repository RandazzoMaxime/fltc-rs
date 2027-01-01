use nalgebra::{DMatrix, Matrix3, Vector3};

fn main() {
    let m = Matrix3::new(4.0, 1.0, 2.0, 1.0, 3.0, 0.0, 2.0, 0.0, 5.0f64);
    let b = Vector3::new(1.0, 2.0, 3.0);
    println!("{:.9}", m.lu().solve(&b).unwrap());
    println!("{:.9}", m.determinant());
    let d = DMatrix::from_fn(6, 6, |i, j| 1.0 / (1.0 + i as f64 + j as f64));
    println!("{:.6}", d.clone().svd(false, false).singular_values);
    println!("{:.6}", (d.symmetric_eigen().eigenvalues).sum());
}
