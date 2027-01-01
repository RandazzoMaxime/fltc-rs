//! Memory of Vulkan on the software GPU, handed out by the allocator: what is read back from it.
use ash::vk;
use gpu_allocator::MemoryLocation;
use gpu_allocator::vulkan::{AllocationCreateDesc, AllocationScheme, Allocator, AllocatorCreateDesc};

fn main() {
    // SAFETY: every handle is used with the device that made it, and is destroyed after its memory is freed.
    unsafe {
        let entry = ash::Entry::load().expect("no Vulkan loader");
        let app = vk::ApplicationInfo::default().api_version(vk::API_VERSION_1_1);
        let instance = entry.create_instance(&vk::InstanceCreateInfo::default().application_info(&app), None).unwrap();
        let physical = instance.enumerate_physical_devices().unwrap()[0];
        let priorities = [1.0];
        let queues = [vk::DeviceQueueCreateInfo::default().queue_priorities(&priorities)];
        let device =
            instance.create_device(physical, &vk::DeviceCreateInfo::default().queue_create_infos(&queues), None).unwrap();
        let mut allocator = Allocator::new(&AllocatorCreateDesc {
            instance: instance.clone(),
            device: device.clone(),
            physical_device: physical,
            debug_settings: Default::default(),
            buffer_device_address: false,
            allocation_sizes: Default::default(),
        })
        .unwrap();
        let mut all = Vec::new();
        for i in 0..40u64 {
            let size = 64 + i * 113;
            let info = vk::BufferCreateInfo::default().size(size).usage(vk::BufferUsageFlags::STORAGE_BUFFER);
            let buffer = device.create_buffer(&info, None).unwrap();
            let mut allocation = allocator
                .allocate(&AllocationCreateDesc {
                    name: "bench",
                    requirements: device.get_buffer_memory_requirements(buffer),
                    location: MemoryLocation::CpuToGpu,
                    linear: true,
                    allocation_scheme: AllocationScheme::GpuAllocatorManaged,
                })
                .unwrap();
            device.bind_buffer_memory(buffer, allocation.memory(), allocation.offset()).unwrap();
            let slice = allocation.mapped_slice_mut().unwrap();
            slice[..size as usize].fill(i as u8);
            all.push((buffer, allocation, size));
        }
        let mut sum = 0u64;
        for (buffer, allocation, size) in all {
            sum += allocation.mapped_slice().unwrap()[..size as usize].iter().map(|&b| u64::from(b)).sum::<u64>();
            println!("{size} at {}", allocation.offset());
            allocator.free(allocation).unwrap();
            device.destroy_buffer(buffer, None);
        }
        println!("sum {sum}");
        drop(allocator);
        device.destroy_device(None);
        instance.destroy_instance(None);
    }
}
