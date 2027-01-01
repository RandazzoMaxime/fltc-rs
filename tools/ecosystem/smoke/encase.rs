use encase::{ShaderType, StorageBuffer, UniformBuffer};

#[derive(Debug, Default, ShaderType)]
struct Light {
    position: [f32; 3],
    strength: f32,
    color: [u32; 4],
}

#[derive(Debug, Default, ShaderType)]
struct Scene {
    count: u32,
    #[shader(size(runtime))]
    lights: Vec<Light>,
}

fn main() {
    let scene = Scene {
        count: 3,
        lights: (0..3).map(|i| Light { position: [i as f32, 2.0, 3.0], strength: 0.5, color: [i, 1, 2, 3] }).collect(),
    };
    let mut buffer = StorageBuffer::new(Vec::<u8>::new());
    buffer.write(&scene).unwrap();
    println!("{:?}", buffer.as_ref());
    let back: Scene = buffer.create().unwrap();
    println!("{back:?}");
    let mut uniform = UniformBuffer::new(Vec::<u8>::new());
    uniform.write(&scene.lights[2]).unwrap();
    println!("{} {:?}", Light::min_size(), uniform.as_ref());
}
