use ndarray::{Array, Array2, Axis, s};

fn main() {
    let a: Array2<f64> = Array::from_shape_fn((4, 5), |(i, j)| (i * 5 + j) as f64);
    let b = a.dot(&a.t());
    println!("{b}");
    println!("{}", a.sum_axis(Axis(0)));
    println!("{}", a.slice(s![1..;2, ..;-1]));
    println!("{:?}", a.mean());
}
