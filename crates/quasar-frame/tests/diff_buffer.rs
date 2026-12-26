//! Buffers that upload only what changed, on a Vulkan device
//! (`--include-ignored`).
use quasar_frame::{DiffBuffer, Gpu, StagingBatch};
use vulkanic_gal::*;

const BLOCK: usize = 4 << 10;

/// The first `size` bytes on the graphics card.
fn read(gpu: &Gpu, buffer: &DiffBuffer, size: usize) -> Vec<u8> {
    let copy = gpu.device.create_buffer(&BufferDescriptor {
        label: Some("read"),
        size: size as u64,
        usage: BufferUsages::MAP_READ | BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut encoder = gpu.encoder("read");
    encoder.copy_buffer_to_buffer(buffer.buffer(), 0, &copy, 0, size as u64);
    gpu.queue.submit([encoder.finish()]);
    copy.slice(..).map_async(MapMode::Read, |r| r.unwrap());
    gpu.wait().unwrap();
    copy.slice(..).get_mapped_range().unwrap().to_vec()
}

fn buffer(gpu: &Gpu) -> DiffBuffer {
    let usage = BufferUsages::STORAGE | BufferUsages::COPY_SRC;
    DiffBuffer::new(gpu, "test", usage, 4 * BLOCK as u64).unwrap()
}

#[test]
#[ignore = "requires Vulkan"]
fn only_what_changed_is_uploaded() {
    let gpu = Gpu::headless().unwrap();
    for staged in [false, true] {
        let mut buffer = buffer(&gpu);
        let mut bytes = vec![7u8; 4 * BLOCK];
        let mut change = |bytes: &[u8], uploaded: usize| {
            let sent = if staged {
                let mut uploads = StagingBatch::new(&gpu);
                let sent = buffer.stage(&gpu, &mut uploads, bytes).unwrap();
                let mut encoder = gpu.encoder("uploads");
                uploads.encode(&mut encoder);
                gpu.queue.submit([encoder.finish()]);
                sent
            } else {
                buffer.write(&gpu, bytes).unwrap()
            };
            assert_eq!((sent, buffer.bytes()), (uploaded, bytes));
            assert!(read(&gpu, &buffer, bytes.len()) == bytes);
            buffer.generation()
        };
        change(&bytes, 4 * BLOCK);
        change(&bytes, 0);
        bytes[BLOCK + 5] = 1;
        change(&bytes, BLOCK);
        // Fewer upload nothing, and more only what is new.
        change(&bytes[..2 * BLOCK], 0);
        assert_eq!(change(&bytes, 2 * BLOCK), 0);
        // A larger buffer needs everything.
        bytes.extend([9; 4]);
        assert_eq!(change(&bytes, 4 * BLOCK + 4), 1);
        change(&bytes, 0);
        assert!(buffer.write(&gpu, &bytes[..7]).is_err());
        assert_eq!(buffer.write(&gpu, &bytes).unwrap(), 0, "as it was");
    }
}

/// A frame that fails takes its uploads with it, wherever it stops.
#[test]
#[ignore = "requires Vulkan"]
fn what_a_dropped_frame_had_is_uploaded_again() {
    let gpu = Gpu::headless().unwrap();
    let mut buffer = buffer(&gpu);
    let mut bytes = vec![0u8; 4 * BLOCK];
    let mut frame = |value: u8, stop: usize| {
        bytes[0] = value;
        let mut uploads = StagingBatch::new(&gpu);
        let sent = buffer.stage(&gpu, &mut uploads, &bytes).unwrap();
        if stop == 0 {
            return sent;
        }
        let mut encoder = gpu.encoder("frame");
        uploads.encode(&mut encoder);
        if stop == 1 {
            return sent;
        }
        let commands = encoder.finish();
        if stop == 2 {
            return sent;
        }
        gpu.queue.submit([commands]);
        assert!(read(&gpu, &buffer, bytes.len()) == bytes);
        sent
    };
    assert_eq!(frame(1, 3), 4 * BLOCK);
    assert_eq!(frame(2, 3), BLOCK);
    for stop in 0..3 {
        assert_eq!(frame(3 + stop as u8, stop), BLOCK);
        assert_eq!(frame(3 + stop as u8, 3), 4 * BLOCK, "stopped at {stop}");
        assert_eq!(frame(3 + stop as u8, 3), 0);
    }
}
