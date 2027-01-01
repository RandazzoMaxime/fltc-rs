use tiny_skia::{FillRule, Paint, PathBuilder, Pixmap, Stroke, Transform};

fn main() {
    let mut pixmap = Pixmap::new(128, 128).unwrap();
    let mut paint = Paint::default();
    paint.set_color_rgba8(20, 120, 220, 200);
    let circle = PathBuilder::from_circle(64.0, 64.0, 50.0).unwrap();
    pixmap.fill_path(&circle, &paint, FillRule::Winding, Transform::from_rotate_at(30.0, 64.0, 64.0), None);
    let mut path = PathBuilder::new();
    path.move_to(5.0, 5.0);
    path.cubic_to(120.0, 10.0, 10.0, 120.0, 123.0, 123.0);
    paint.set_color_rgba8(220, 50, 20, 255);
    let stroke = Stroke { width: 7.5, ..Stroke::default() };
    pixmap.stroke_path(&path.finish().unwrap(), &paint, &stroke, Transform::identity(), None);
    let sum = pixmap.data().iter().fold(0u64, |a, &b| a.wrapping_mul(31).wrapping_add(b as u64));
    println!("{sum} {}", pixmap.encode_png().unwrap().len());
}
