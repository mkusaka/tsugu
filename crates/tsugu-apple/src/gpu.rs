use metal::{
    Buffer, CommandQueue, CompileOptions, ComputePipelineState, Device, MTLCommandBufferStatus,
    MTLResourceOptions, MTLSize,
};
use objc::rc::autoreleasepool;
use std::sync::OnceLock;

struct Runtime {
    device: Device,
    queue: CommandQueue,
    pipeline: ComputePipelineState,
}

fn runtime() -> Option<&'static Runtime> {
    static SHARED: OnceLock<Option<Runtime>> = OnceLock::new();
    SHARED
        .get_or_init(|| {
            autoreleasepool(|| {
                let device = Device::system_default()?;
                let library = device
                    .new_library_with_source(include_str!("project.metal"), &CompileOptions::new())
                    .ok()?;
                let kernel = library.get_function("project", None).ok()?;
                let pipeline = device
                    .new_compute_pipeline_state_with_function(&kernel)
                    .ok()?;
                if pipeline.thread_execution_width() != 32 {
                    return None;
                }
                let queue = device.new_command_queue();
                Some(Runtime {
                    device,
                    queue,
                    pipeline,
                })
            })
        })
        .as_ref()
}

pub struct PackedMatrix {
    weights: Buffer,
    shape: [u32; 4],
}

impl PackedMatrix {
    pub fn device_available() -> bool {
        Device::system_default().is_some()
    }

    /// Validate all indexing before copying immutable weights to shared storage.
    pub fn new(bytes: &[u8], kind: u64, cols: usize, rows: usize) -> Option<Self> {
        let (elements, size) = match kind {
            6 => (32, 22),
            8 => (32, 34),
            12 => (256, 144),
            13 => (256, 176),
            14 => (256, 210),
            _ => return None,
        };
        if cols == 0 || rows == 0 || !cols.is_multiple_of(elements) || bytes.len() > 512 << 20 {
            return None;
        }
        let stride = (cols / elements).checked_mul(size)?;
        if stride.checked_mul(rows)? != bytes.len() || cols > 131072 || rows > 262144 {
            return None;
        }
        let runtime = runtime()?;
        if bytes.len() as u64 > runtime.device.max_buffer_length() {
            return None;
        }
        let weights = runtime.device.new_buffer_with_data(
            bytes.as_ptr().cast(),
            bytes.len() as u64,
            MTLResourceOptions::StorageModeShared,
        );
        Some(Self {
            weights,
            shape: [kind as u32, cols as u32, rows as u32, stride as u32],
        })
    }

    pub fn project(&self, input: &[f32]) -> Option<Vec<f32>> {
        let cols = self.shape[1] as usize;
        let rows = self.shape[2] as usize;
        if input.is_empty() || !input.len().is_multiple_of(cols) || input.len() / cols > 32 {
            return None;
        }
        let batch = input.len() / cols;
        let runtime = runtime()?;
        autoreleasepool(|| {
            let x = runtime.device.new_buffer_with_data(
                input.as_ptr().cast(),
                std::mem::size_of_val(input) as u64,
                MTLResourceOptions::StorageModeShared,
            );
            let y = runtime.device.new_buffer(
                (rows * batch * 4) as u64,
                MTLResourceOptions::StorageModeShared,
            );
            let command = runtime.queue.new_command_buffer();
            let encoder = command.new_compute_command_encoder();
            encoder.set_compute_pipeline_state(&runtime.pipeline);
            encoder.set_buffer(0, Some(&self.weights), 0);
            encoder.set_buffer(1, Some(&x), 0);
            encoder.set_buffer(2, Some(&y), 0);
            encoder.set_bytes(3, 16, self.shape.as_ptr().cast());
            encoder.dispatch_thread_groups(
                MTLSize::new(rows as u64, batch as u64, 1),
                MTLSize::new(32, 1, 1),
            );
            encoder.end_encoding();
            command.commit();
            command.wait_until_completed();
            if command.status() != MTLCommandBufferStatus::Completed {
                return None;
            }
            let ptr = y.contents().cast::<f32>();
            if ptr.is_null() || !ptr.is_aligned() {
                return None;
            }
            // SAFETY: One SIMD group writes each output. The command completed,
            // the shared buffer contains exactly rows * batch f32 values,
            // and the owned vector is copied before the buffer is released.
            Some(unsafe { std::slice::from_raw_parts(ptr, rows * batch) }.to_vec())
        })
    }
}
