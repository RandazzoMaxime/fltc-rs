use lyon::math::point;
use lyon::path::Path;
use lyon::tessellation::{
    BuffersBuilder, FillOptions, FillTessellator, FillVertex, StrokeOptions, StrokeTessellator, StrokeVertex,
    VertexBuffers,
};

fn main() {
    let mut b = Path::builder();
    b.begin(point(0.0, 0.0));
    b.line_to(point(100.0, 10.0));
    b.cubic_bezier_to(point(120.0, 80.0), point(40.0, 140.0), point(-20.0, 90.0));
    b.quadratic_bezier_to(point(60.0, 30.0), point(30.0, 120.0));
    b.end(true);
    let path = b.build();
    let mut mesh: VertexBuffers<[f32; 2], u16> = VertexBuffers::new();
    FillTessellator::new()
        .tessellate_path(
            &path,
            &FillOptions::tolerance(0.05),
            &mut BuffersBuilder::new(&mut mesh, |v: FillVertex| v.position().to_array()),
        )
        .unwrap();
    println!("fill {} {} {:?}", mesh.vertices.len(), mesh.indices.len(), &mesh.vertices[..4]);
    let mut mesh: VertexBuffers<[f32; 2], u16> = VertexBuffers::new();
    StrokeTessellator::new()
        .tessellate_path(
            &path,
            &StrokeOptions::tolerance(0.05).with_line_width(3.0),
            &mut BuffersBuilder::new(&mut mesh, |v: StrokeVertex| v.position().to_array()),
        )
        .unwrap();
    let sum: f32 = mesh.vertices.iter().map(|p| p[0] + p[1]).sum();
    println!("stroke {} {} {sum}", mesh.vertices.len(), mesh.indices.len());
}
