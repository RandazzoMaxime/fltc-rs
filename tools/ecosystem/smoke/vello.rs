//! Shapes drawn by the GPU renderer into a texture on the software GPU: a hash of the pixels.
use std::future::Future;
use std::pin::pin;
use std::task::{Context, Poll, Waker};
use vello_common::kurbo::{Circle, Rect, Shape, Stroke};
use vello_common::peniko::color::palette::css::{BLUE, ORANGE, WHITE};
use vello_gpu::Scene;

fn block_on<F: Future>(f: F) -> F::Output {
    let mut f = pin!(f);
    let mut cx = Context::from_waker(Waker::noop());
    loop {
        if let Poll::Ready(x) = f.as_mut().poll(&mut cx) {
            return x;
        }
    }
}

fn main() {
    let (width, height) = (256u16, 256u16);
    let mut scene = Scene::new(width, height);
    scene.set_paint(WHITE);
    scene.fill_rect(&Rect::new(0.0, 0.0, 256.0, 256.0));
    scene.set_paint(BLUE);
    scene.fill_path(&Circle::new((110.0, 120.0), 70.0).to_path(0.1));
    scene.set_stroke(Stroke::new(9.0));
    scene.set_paint(ORANGE);
    scene.stroke_path(&Circle::new((160.0, 150.0), 60.0).to_path(0.1));

    let instance = wgpu::Instance::default();
    let adapter = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())).expect("no adapter");
    let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).expect("no device");
    let size = wgpu::Extent3d { width: width.into(), height: height.into(), depth_or_array_layers: 1 };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = texture.create_view(&Default::default());
    let (mut renderer, mut resources) = vello_gpu::Renderer::new(
        &device,
        &queue,
        &vello_gpu::RenderTargetConfig { format: texture.format(), width, height },
    );
    let depth = renderer.create_depth_texture_view(&vello_gpu::RenderSize { width, height });
    let mut encoder = device.create_command_encoder(&Default::default());
    renderer
        .render(
            &scene,
            &mut resources,
            &mut encoder,
            vello_gpu::RenderTarget { view: &view, depth_view: Some(&depth) },
            &vello_gpu::TextureBindings::new(),
            vello_gpu::RenderOptions::default(),
        )
        .unwrap();
    let row = u32::from(width) * 4;
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: u64::from(row) * u64::from(height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: None },
        },
        size,
    );
    queue.submit([encoder.finish()]);
    buffer.slice(..).map_async(wgpu::MapMode::Read, |r| r.unwrap());
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    let pixels = buffer.slice(..).get_mapped_range().unwrap().to_vec();
    for (x, y) in [(2, 2), (110, 120), (220, 150)] {
        println!("{x},{y} {:?}", &pixels[(y * 256 + x) * 4..][..4]);
    }
    println!("hash {}", pixels.iter().fold(0u64, |a, &b| a.wrapping_mul(31).wrapping_add(u64::from(b))));
}
