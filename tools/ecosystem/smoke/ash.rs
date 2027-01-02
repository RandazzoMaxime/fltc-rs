//! Fills and copies buffers with the commands of Vulkan on the software GPU: their sum.
use ash::vk;

unsafe fn buffer(
    device: &ash::Device,
    memory_type: u32,
    size: u64,
) -> (vk::Buffer, vk::DeviceMemory) {
    unsafe {
        let info = vk::BufferCreateInfo::default()
            .size(size)
            .usage(vk::BufferUsageFlags::TRANSFER_SRC | vk::BufferUsageFlags::TRANSFER_DST);
        let buffer = device.create_buffer(&info, None).unwrap();
        let needs = device.get_buffer_memory_requirements(buffer);
        let alloc = vk::MemoryAllocateInfo::default().allocation_size(needs.size).memory_type_index(memory_type);
        let memory = device.allocate_memory(&alloc, None).unwrap();
        device.bind_buffer_memory(buffer, memory, 0).unwrap();
        (buffer, memory)
    }
}

fn main() {
    const SIZE: u64 = 1 << 16;
    // SAFETY: every handle is used with the device that made it, and the memory is host visible.
    unsafe {
        let entry = ash::Entry::load().expect("no Vulkan loader");
        let app = vk::ApplicationInfo::default().api_version(vk::API_VERSION_1_1);
        let instance = entry.create_instance(&vk::InstanceCreateInfo::default().application_info(&app), None).unwrap();
        let physical = instance.enumerate_physical_devices().unwrap()[0];
        let family = instance
            .get_physical_device_queue_family_properties(physical)
            .iter()
            .position(|f| f.queue_flags.contains(vk::QueueFlags::GRAPHICS))
            .unwrap() as u32;
        let priorities = [1.0];
        let queues = [vk::DeviceQueueCreateInfo::default().queue_family_index(family).queue_priorities(&priorities)];
        let device =
            instance.create_device(physical, &vk::DeviceCreateInfo::default().queue_create_infos(&queues), None).unwrap();
        let queue = device.get_device_queue(family, 0);
        let memories = instance.get_physical_device_memory_properties(physical);
        let wanted = vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT;
        let memory_type = (0..memories.memory_type_count)
            .find(|&i| memories.memory_types[i as usize].property_flags.contains(wanted))
            .unwrap();
        let (source, source_memory) = buffer(&device, memory_type, SIZE);
        let (target, target_memory) = buffer(&device, memory_type, SIZE);
        let pool = device
            .create_command_pool(&vk::CommandPoolCreateInfo::default().queue_family_index(family), None)
            .unwrap();
        let commands = device
            .allocate_command_buffers(
                &vk::CommandBufferAllocateInfo::default().command_pool(pool).command_buffer_count(1),
            )
            .unwrap()[0];
        device.begin_command_buffer(commands, &vk::CommandBufferBeginInfo::default()).unwrap();
        device.cmd_fill_buffer(commands, source, 0, SIZE, 0x0101_0203);
        let words: Vec<u8> = (0..1024u32).flat_map(u32::to_le_bytes).collect();
        device.cmd_update_buffer(commands, source, 256, &words);
        let barrier = [vk::MemoryBarrier::default()
            .src_access_mask(vk::AccessFlags::TRANSFER_WRITE)
            .dst_access_mask(vk::AccessFlags::TRANSFER_READ)];
        device.cmd_pipeline_barrier(
            commands,
            vk::PipelineStageFlags::TRANSFER,
            vk::PipelineStageFlags::TRANSFER,
            vk::DependencyFlags::empty(),
            &barrier,
            &[],
            &[],
        );
        let regions = [
            vk::BufferCopy { src_offset: 0, dst_offset: SIZE / 2, size: SIZE / 2 },
            vk::BufferCopy { src_offset: SIZE / 2, dst_offset: 0, size: SIZE / 2 },
        ];
        device.cmd_copy_buffer(commands, source, target, &regions);
        device.end_command_buffer(commands).unwrap();
        let buffers = [commands];
        device.queue_submit(queue, &[vk::SubmitInfo::default().command_buffers(&buffers)], vk::Fence::null()).unwrap();
        device.device_wait_idle().unwrap();
        let mapped = device.map_memory(target_memory, 0, SIZE, vk::MemoryMapFlags::empty()).unwrap();
        let bytes = std::slice::from_raw_parts(mapped as *const u8, SIZE as usize);
        println!("sum {}", bytes.iter().map(|&b| u64::from(b)).sum::<u64>());
        println!("hash {}", bytes.iter().fold(0u64, |a, &b| a.wrapping_mul(31).wrapping_add(u64::from(b))));
        device.unmap_memory(target_memory);
        device.destroy_command_pool(pool, None);
        for (b, m) in [(source, source_memory), (target, target_memory)] {
            device.destroy_buffer(b, None);
            device.free_memory(m, None);
        }
        device.destroy_device(None);
        instance.destroy_instance(None);
    }
}
