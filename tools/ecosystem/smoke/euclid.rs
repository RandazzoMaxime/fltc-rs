use euclid::{Angle, Box2D, Transform2D, point2, size2, vec2};

struct World;
struct Screen;

fn main() {
    let t = Transform2D::<f32, World, World>::rotation(Angle::degrees(30.0))
        .then_translate(vec2(10.0, -5.0))
        .then_scale(2.0, 3.0)
        .with_destination::<Screen>();
    let p = t.transform_point(point2(1.0, 2.0));
    println!("{p:?} {:?}", t.inverse().unwrap().transform_point(p));
    let a: Box2D<i32, World> = Box2D::from_origin_and_size(point2(0, 0), size2(10, 10));
    let b = a.translate(vec2(4, 7));
    println!("{:?} {:?} {}", a.intersection(&b), a.union(&b), a.area());
}
