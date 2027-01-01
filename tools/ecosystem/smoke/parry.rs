use parry3d::math::{Pose, Vector};
use parry3d::query::{self, Ray, RayCast};
use parry3d::shape::{Ball, Cuboid};

fn main() {
    let ball = Ball::new(0.5);
    let cube = Cuboid::new(Vector::new(1.0, 2.0, 0.5));
    for x in [0.5, 1.4, 3.0] {
        let a = Pose::translation(x, 0.25, 0.0);
        let b = Pose::identity();
        println!("{:?}", query::distance(&a, &ball, &b, &cube));
        println!("{:?}", query::intersection_test(&a, &ball, &b, &cube).unwrap());
        println!("{:?}", query::contact(&a, &ball, &b, &cube, 0.1).unwrap().map(|c| c.dist));
    }
    let ray = Ray::new(Vector::new(-5.0, 0.0, 0.0), Vector::new(1.0, 0.1, 0.0));
    println!("{:?}", cube.cast_ray_and_get_normal(&Pose::identity(), &ray, 100.0, true));
}
