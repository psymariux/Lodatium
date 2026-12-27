use lodatium_util::math::vector3::Vector3;

use crate::generation::noise::router::{
    chunk_noise_router::{ChunkNoiseFunctionComponent, StaticChunkNoiseFunctionComponentImpl},
    density_volume::{DensityBuffer, DensityVolume},
};

use super::NoiseFunctionComponentRange;

/// Above this many input blocks per output value, point samples are cheaper than one volume.
const EXPECTED_VALUE_TO_VOLUME_COST_RATIO: i64 = 16;

/// Java `DomainWarpFunction`: samples its input at the position moved by three offsets.
pub struct DomainWarp {
    pub(crate) input_index: usize,
    pub(crate) offset_indices: [usize; 3],
    /// The input has no Y axis, so it is sampled at `y = 0` and the Y offset is not needed.
    flat: bool,
    min_value: f32,
    max_value: f32,
}

impl DomainWarp {
    #[must_use]
    pub const fn new(
        input_index: usize,
        offset_indices: [usize; 3],
        flat: bool,
        (min_value, max_value): (f32, f32),
    ) -> Self {
        Self {
            input_index,
            offset_indices,
            flat,
            min_value,
            max_value,
        }
    }
}

impl NoiseFunctionComponentRange for DomainWarp {
    #[inline]
    fn min(&self) -> f32 {
        self.min_value
    }

    #[inline]
    fn max(&self) -> f32 {
        self.max_value
    }
}

impl StaticChunkNoiseFunctionComponentImpl for DomainWarp {
    fn sample(
        &self,
        component_stack: &mut [ChunkNoiseFunctionComponent],
        pos: &Vector3<i32>,
    ) -> f32 {
        let mut offset = |axis: usize| {
            ChunkNoiseFunctionComponent::sample_from_stack(
                &mut component_stack[..=self.offset_indices[axis]],
                pos,
            ) as i32
        };
        let x = pos.x.wrapping_add(offset(0));
        let z = pos.z.wrapping_add(offset(2));
        let y = if self.flat {
            0
        } else {
            pos.y.wrapping_add(offset(1))
        };
        ChunkNoiseFunctionComponent::sample_from_stack(
            &mut component_stack[..=self.input_index],
            &Vector3::new(x, y, z),
        )
    }

    fn sample_volume(
        &self,
        component_stack: &mut [ChunkNoiseFunctionComponent],
        buffer: &mut [f32],
        volume: &DensityVolume,
    ) {
        let mut positions = Vec::with_capacity(volume.size());
        for z in 0..volume.size_z {
            for x in 0..volume.size_x {
                for y in 0..volume.size_y {
                    let block_y = if self.flat { 0 } else { volume.block_y(y) };
                    positions.push([volume.block_x(x), block_y, volume.block_z(z)]);
                }
            }
        }
        let mut min = [i32::MAX; 3];
        let mut max = [i32::MIN; 3];
        for axis in 0..3 {
            let moved = axis != 1 || !self.flat;
            if moved {
                ChunkNoiseFunctionComponent::sample_volume_from_stack(
                    &mut component_stack[..=self.offset_indices[axis]],
                    buffer,
                    volume,
                );
            }
            for (position, &offset) in positions.iter_mut().zip(buffer.iter()) {
                if moved {
                    position[axis] = position[axis].wrapping_add(offset as i32);
                }
                min[axis] = min[axis].min(position[axis]);
                max[axis] = max[axis].max(position[axis]);
            }
        }

        let input = &mut component_stack[..=self.input_index];
        let sizes: [i64; 3] =
            std::array::from_fn(|axis| i64::from(max[axis]) - i64::from(min[axis]) + 1);
        let limit = volume.size() as i64 * EXPECTED_VALUE_TO_VOLUME_COST_RATIO;
        let input_size = sizes
            .iter()
            .try_fold(1i64, |total, &size| total.checked_mul(size));
        if input_size.is_none_or(|size| size > limit) {
            for (value, &[x, y, z]) in buffer.iter_mut().zip(&positions) {
                *value =
                    ChunkNoiseFunctionComponent::sample_from_stack(input, &Vector3::new(x, y, z));
            }
            return;
        }
        let input_volume = DensityVolume::with_block_step(
            sizes[0] as usize,
            sizes[1] as usize,
            sizes[2] as usize,
            min[0],
            min[1],
            min[2],
        );
        let mut values = DensityBuffer::acquire(&input_volume);
        ChunkNoiseFunctionComponent::sample_volume_from_stack(input, &mut values, &input_volume);
        for (value, position) in buffer.iter_mut().zip(&positions) {
            let [x, y, z] = std::array::from_fn(|axis| (position[axis] - min[axis]) as usize);
            *value = values[input_volume.index_unchecked(x, y, z)];
        }
    }
}
