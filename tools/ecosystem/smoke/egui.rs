fn main() {
    let context = egui::Context::default();
    let (mut value, mut on, mut text) = (42.0, true, String::from("hello"));
    for frame in 0..3 {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(Default::default(), egui::vec2(640.0, 480.0))),
            time: Some(f64::from(frame)),
            ..Default::default()
        };
        let output = context.run_ui(input, |ui| {
            ui.heading("Bench");
            ui.label(format!("frame {frame}"));
            ui.add(egui::Slider::new(&mut value, 0.0..=100.0).text("value"));
            ui.checkbox(&mut on, "on");
            ui.text_edit_singleline(&mut text);
            egui::Grid::new("grid").show(ui, |ui| {
                for i in 0..6 {
                    let _ = ui.button(format!("b{i}"));
                    if i % 3 == 2 {
                        ui.end_row();
                    }
                }
            });
        });
        let meshes = context.tessellate(output.shapes, output.pixels_per_point);
        for mesh in &meshes {
            if let egui::epaint::Primitive::Mesh(m) = &mesh.primitive {
                let sum = m.vertices.iter().fold(0u64, |a, v| {
                    a.wrapping_mul(31).wrapping_add(u64::from(v.pos.x.to_bits() ^ v.pos.y.to_bits()))
                });
                println!("{frame} {} {} {sum}", m.vertices.len(), m.indices.len());
            }
        }
    }
}
