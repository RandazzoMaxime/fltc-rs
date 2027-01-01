use rstar::{AABB, RTree};

fn main() {
    let points: Vec<[i64; 2]> = (0..5000i64).map(|i| [i * 7919 % 1009, i * 104_729 % 997]).collect();
    let mut tree = RTree::bulk_load(points);
    println!("{:?}", tree.nearest_neighbor([500, 500]));
    println!("{:?}", tree.nearest_neighbor_iter([0, 0]).take(6).collect::<Vec<_>>());
    let box_ = AABB::from_corners([100, 100], [160, 180]);
    let mut inside: Vec<_> = tree.locate_in_envelope(box_).collect();
    inside.sort();
    println!("{} {:?}", inside.len(), &inside[..3.min(inside.len())]);
    for i in 0..500i64 {
        tree.remove(&[i * 7919 % 1009, i * 104_729 % 997]);
    }
    tree.insert([1, 1]);
    println!("{} {:?}", tree.size(), tree.nearest_neighbor([2, 2]));
}
