use geo::{Area, BooleanOps, Centroid, Contains, ConvexHull, Distance, Euclidean, Haversine, Simplify, line_string, point, polygon};

fn main() {
    let a = polygon![(x: 0.0, y: 0.0), (x: 10.0, y: 0.0), (x: 10.0, y: 10.0), (x: 5.0, y: 4.0), (x: 0.0, y: 10.0)];
    let b = polygon![(x: 2.0, y: 2.0), (x: 14.0, y: 3.0), (x: 8.0, y: 12.0)];
    println!("{} {:?}", a.unsigned_area(), a.centroid());
    println!("{}", a.contains(&point!(x: 1.0, y: 1.0)));
    println!("{:.9}", a.intersection(&b).unsigned_area());
    println!("{:.9}", a.union(&b).unsigned_area());
    println!("{:?}", a.convex_hull());
    let line = line_string![(x: 0.0, y: 0.0), (x: 1.0, y: 0.1), (x: 2.0, y: -0.1), (x: 3.0, y: 5.0)];
    println!("{:?}", line.simplify(0.5));
    println!("{}", Euclidean.distance(point!(x: 0.0, y: 0.0), point!(x: 3.0, y: 4.0)));
    println!("{:.3}", Haversine.distance(point!(x: 9.15, y: 42.3), point!(x: 2.35, y: 48.85)));
}
