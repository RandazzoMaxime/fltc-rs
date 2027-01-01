use h3o::{CellIndex, LatLng, Resolution};

fn main() {
    let here = LatLng::new(42.3, 9.15).unwrap();
    for r in [Resolution::Zero, Resolution::Five, Resolution::Nine, Resolution::Fifteen] {
        let cell = here.to_cell(r);
        println!("{cell} {:.6} {}", cell.area_km2(), LatLng::from(cell));
    }
    let cell = here.to_cell(Resolution::Seven);
    let mut ring: Vec<CellIndex> = cell.grid_disk(3);
    ring.sort();
    println!("{} {:?}", ring.len(), &ring[..5]);
    println!("{:?}", cell.parent(Resolution::Three));
    println!("{}", cell.children_count(Resolution::Ten));
    println!("{:?}", "zz".parse::<CellIndex>().map_err(|e| e.to_string()));
}
