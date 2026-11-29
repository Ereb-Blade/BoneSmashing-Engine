use std::sync::mpsc;

pub(crate) const GPU_TIMESTAMP_FRAME_START: u32 = 0;
pub(crate) const GPU_TIMESTAMP_SHADOW_START: u32 = 1;
pub(crate) const GPU_TIMESTAMP_SHADOW_END: u32 = 2;
pub(crate) const GPU_TIMESTAMP_OPAQUE_START: u32 = 3;
pub(crate) const GPU_TIMESTAMP_OPAQUE_END: u32 = 4;
pub(crate) const GPU_TIMESTAMP_TRANSPARENT_START: u32 = 5;
pub(crate) const GPU_TIMESTAMP_TRANSPARENT_END: u32 = 6;
pub(crate) const GPU_TIMESTAMP_GLASS_START: u32 = 7;
pub(crate) const GPU_TIMESTAMP_GLASS_END: u32 = 8;
pub(crate) const GPU_TIMESTAMP_POSTPROCESS_START: u32 = 9;
pub(crate) const GPU_TIMESTAMP_POSTPROCESS_END: u32 = 10;
pub(crate) const GPU_TIMESTAMP_FRAME_END: u32 = 11;
pub(crate) const GPU_TIMESTAMP_QUERY_COUNT: u32 = 12;
pub(crate) const GPU_TIMESTAMP_BUFFER_SIZE: u64 =
    GPU_TIMESTAMP_QUERY_COUNT as u64 * wgpu::QUERY_SIZE as u64;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct GpuTimingSample {
    pub(crate) frame_ms: f32,
    pub(crate) shadow_map_ms: f32,
    pub(crate) opaque_pass_ms: f32,
    pub(crate) transparent_pass_ms: f32,
    pub(crate) glass_pass_ms: f32,
    pub(crate) postprocess_pass_ms: f32,
}

pub(crate) struct GpuTimestampProfiler {
    query_set: wgpu::QuerySet,
    resolve_buffer: wgpu::Buffer,
    readback_buffer: wgpu::Buffer,
    pending_readback: Option<mpsc::Receiver<Result<(), wgpu::BufferAsyncError>>>,
    timestamp_period_ns: f32,
}

pub(crate) fn gpu_timestamp_features(adapter_features: wgpu::Features) -> wgpu::Features {
    let required =
        wgpu::Features::TIMESTAMP_QUERY | wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS;
    if adapter_features.contains(required) {
        required
    } else {
        wgpu::Features::empty()
    }
}

pub(crate) fn timestamp_delta_ms(start: u64, end: u64, timestamp_period_ns: f32) -> Option<f32> {
    let ticks = end.checked_sub(start)?;
    if !timestamp_period_ns.is_finite() || timestamp_period_ns <= 0.0 {
        return None;
    }
    let milliseconds = (ticks as f64 * timestamp_period_ns as f64 / 1_000_000.0) as f32;
    milliseconds.is_finite().then_some(milliseconds)
}

pub(crate) fn gpu_timing_sample(
    timestamps: [u64; GPU_TIMESTAMP_QUERY_COUNT as usize],
    timestamp_period_ns: f32,
) -> Option<GpuTimingSample> {
    Some(GpuTimingSample {
        frame_ms: timestamp_delta_ms(
            timestamps[GPU_TIMESTAMP_FRAME_START as usize],
            timestamps[GPU_TIMESTAMP_FRAME_END as usize],
            timestamp_period_ns,
        )?,
        shadow_map_ms: timestamp_delta_ms(
            timestamps[GPU_TIMESTAMP_SHADOW_START as usize],
            timestamps[GPU_TIMESTAMP_SHADOW_END as usize],
            timestamp_period_ns,
        )?,
        opaque_pass_ms: timestamp_delta_ms(
            timestamps[GPU_TIMESTAMP_OPAQUE_START as usize],
            timestamps[GPU_TIMESTAMP_OPAQUE_END as usize],
            timestamp_period_ns,
        )?,
        transparent_pass_ms: timestamp_delta_ms(
            timestamps[GPU_TIMESTAMP_TRANSPARENT_START as usize],
            timestamps[GPU_TIMESTAMP_TRANSPARENT_END as usize],
            timestamp_period_ns,
        )?,
        glass_pass_ms: timestamp_delta_ms(
            timestamps[GPU_TIMESTAMP_GLASS_START as usize],
            timestamps[GPU_TIMESTAMP_GLASS_END as usize],
            timestamp_period_ns,
        )?,
        postprocess_pass_ms: timestamp_delta_ms(
            timestamps[GPU_TIMESTAMP_POSTPROCESS_START as usize],
            timestamps[GPU_TIMESTAMP_POSTPROCESS_END as usize],
            timestamp_period_ns,
        )?,
    })
}

impl GpuTimestampProfiler {
    pub(crate) fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Option<Self> {
        let timestamp_period_ns = queue.get_timestamp_period();
        if !timestamp_period_ns.is_finite() || timestamp_period_ns <= 0.0 {
            return None;
        }
        Some(Self {
            query_set: device.create_query_set(&wgpu::QuerySetDescriptor {
                label: Some("GPU frame timestamps"),
                ty: wgpu::QueryType::Timestamp,
                count: GPU_TIMESTAMP_QUERY_COUNT,
            }),
            resolve_buffer: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("GPU timestamp resolve buffer"),
                size: GPU_TIMESTAMP_BUFFER_SIZE,
                usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            }),
            readback_buffer: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("GPU timestamp readback buffer"),
                size: GPU_TIMESTAMP_BUFFER_SIZE,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            }),
            pending_readback: None,
            timestamp_period_ns,
        })
    }

    pub(crate) fn write_start(&self, encoder: &mut wgpu::CommandEncoder) -> bool {
        if self.pending_readback.is_some() {
            return false;
        }
        encoder.write_timestamp(&self.query_set, GPU_TIMESTAMP_FRAME_START);
        true
    }

    pub(crate) fn write_timestamp(&self, encoder: &mut wgpu::CommandEncoder, query_index: u32) {
        encoder.write_timestamp(&self.query_set, query_index);
    }

    pub(crate) fn write_end_and_resolve(&self, encoder: &mut wgpu::CommandEncoder) {
        encoder.write_timestamp(&self.query_set, GPU_TIMESTAMP_FRAME_END);
        encoder.resolve_query_set(
            &self.query_set,
            0..GPU_TIMESTAMP_QUERY_COUNT,
            &self.resolve_buffer,
            0,
        );
        encoder.copy_buffer_to_buffer(
            &self.resolve_buffer,
            0,
            &self.readback_buffer,
            0,
            GPU_TIMESTAMP_BUFFER_SIZE,
        );
    }

    pub(crate) fn map_after_submit(&mut self) {
        let (sender, receiver) = mpsc::channel();
        self.readback_buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                let _ = sender.send(result);
            });
        self.pending_readback = Some(receiver);
    }

    pub(crate) fn poll(
        &mut self,
        device: &wgpu::Device,
    ) -> Result<Option<GpuTimingSample>, String> {
        device
            .poll(wgpu::PollType::Poll)
            .map_err(|error| format!("Could not poll GPU timestamp queries: {error}"))?;
        let Some(receiver) = self.pending_readback.as_ref() else {
            return Ok(None);
        };
        match receiver.try_recv() {
            Ok(Ok(())) => {
                let timestamps = {
                    let mapped = self.readback_buffer.slice(..).get_mapped_range();
                    bytemuck::try_cast_slice::<u8, u64>(&mapped)
                        .ok()
                        .filter(|values| values.len() == GPU_TIMESTAMP_QUERY_COUNT as usize)
                        .and_then(|values| values.try_into().ok())
                };
                self.readback_buffer.unmap();
                self.pending_readback = None;
                let Some(timestamps) = timestamps else {
                    return Err("GPU timestamp readback had an invalid size".to_owned());
                };
                gpu_timing_sample(timestamps, self.timestamp_period_ns)
                    .map(Some)
                    .ok_or_else(|| "GPU timestamp values were invalid".to_owned())
            }
            Ok(Err(error)) => {
                self.pending_readback = None;
                Err(format!("Could not map GPU timestamp results: {error}"))
            }
            Err(mpsc::TryRecvError::Empty) => Ok(None),
            Err(mpsc::TryRecvError::Disconnected) => {
                self.pending_readback = None;
                Err("GPU timestamp readback channel disconnected".to_owned())
            }
        }
    }
}
