use las::{Builder, Color, Point, Reader, Writer, point::Format};
use std::io::Cursor;

fn main() {
    let mut builder = Builder::from((1, 4));
    builder.point_format = Format::new(3).unwrap();
    let mut writer = Writer::new(Cursor::new(Vec::new()), builder.into_header().unwrap()).unwrap();
    for i in 0..1000u16 {
        let point = Point {
            x: f64::from(i) * 0.5,
            y: f64::from(i % 37),
            z: f64::from(i % 11) - 3.25,
            intensity: i,
            gps_time: Some(f64::from(i)),
            color: Some(Color::new(i, 2 * i, 3)),
            ..Default::default()
        };
        writer.write_point(point).unwrap();
    }
    writer.close().unwrap();
    let bytes = writer.into_inner().unwrap().into_inner();
    let mut reader = Reader::new(Cursor::new(bytes)).unwrap();
    println!("{} {:?}", reader.header().number_of_points(), reader.header().bounds());
    let points = reader.read_all().unwrap();
    let sum = points.x().chain(points.y()).chain(points.z()).sum::<f64>();
    let sum = (sum, points.intensity().map(u64::from).sum::<u64>());
    println!("{sum:?}");
}
