use lodatium_util::math::vector3::Vector3;

use crate::generation::noise::router::{
    chunk_noise_router::{ChunkNoiseFunctionComponent, StaticChunkNoiseFunctionComponentImpl},
    density_volume::{DensityBuffer, DensityVolume},
};

use super::{NoiseFunctionComponentRange, range};

/// Java `UpscaleFunction.Mode`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum UpscaleMode {
    NearestNeighbor,
    InterpolateLinear,
    InterpolateCosine,
    InterpolateCubic,
    BSplineCubic,
}

impl UpscaleMode {
    const fn samples_before(self) -> i32 {
        match self {
            Self::NearestNeighbor | Self::InterpolateLinear | Self::InterpolateCosine => 0,
            Self::InterpolateCubic | Self::BSplineCubic => 1,
        }
    }

    const fn samples_after(self) -> i32 {
        match self {
            Self::NearestNeighbor => 0,
            Self::InterpolateLinear | Self::InterpolateCosine => 1,
            Self::InterpolateCubic | Self::BSplineCubic => 2,
        }
    }

    const fn sample_count(self) -> usize {
        (self.samples_before() + 1 + self.samples_after()) as usize
    }

    const fn exact_value_on_vertex(self) -> bool {
        !matches!(self, Self::BSplineCubic)
    }

    /// Weights of the samples around a cell, `alpha` of the way through it.
    fn coefficients(self, alpha: f32) -> [f32; 4] {
        let square = alpha * alpha;
        let cube = alpha * alpha * alpha;
        match self {
            Self::NearestNeighbor => [1.0, 0.0, 0.0, 0.0],
            Self::InterpolateLinear => [1.0 - alpha, alpha, 0.0, 0.0],
            Self::InterpolateCosine => {
                let cosine = lodatium_util::math::cos(std::f32::consts::PI * alpha);
                let eased = -(cosine - 1.0) / 2.0;
                [1.0 - eased, eased, 0.0, 0.0]
            }
            Self::InterpolateCubic => [
                -0.5 * cube + square - 0.5 * alpha,
                1.5 * cube - 2.5 * square + 1.0,
                -1.5 * cube + 2.0 * square + 0.5 * alpha,
                0.5 * cube - 0.5 * square,
            ],
            Self::BSplineCubic => {
                let rest = 1.0 - alpha;
                [
                    rest * rest * rest / 6.0,
                    (3.0 * cube - 6.0 * square + 4.0) / 6.0,
                    (-3.0 * cube + 3.0 * square + 3.0 * alpha + 1.0) / 6.0,
                    cube / 6.0,
                ]
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct UpscaleAxis {
    pub mode: UpscaleMode,
    pub cell_size: i32,
}

/// Java `Upscaler.AxisPlan`: how one axis of an output volume maps to input cells.
#[derive(Clone, Copy)]
struct AxisPlan {
    axis: UpscaleAxis,
    exactly_aligned: bool,
    sample_count: usize,
    sample_min_block: i32,
    sample_step: i32,
    output_count: i32,
    min_output: i32,
}

impl UpscaleAxis {
    fn plan(self, min_block: i32, size: usize, step: i32) -> Option<AxisPlan> {
        let cell_size = self.cell_size;
        let step = if size == 1 { cell_size } else { step };
        let max_block = min_block + (size as i32 - 1) * step;
        let min_aligned = min_block % cell_size == 0;
        let max_aligned = max_block % cell_size == 0;
        let exact = self.mode.exact_value_on_vertex();
        if step % cell_size == 0 && min_aligned && exact {
            return Some(AxisPlan {
                axis: Self {
                    mode: UpscaleMode::NearestNeighbor,
                    cell_size: 1,
                },
                exactly_aligned: true,
                sample_count: size,
                sample_min_block: min_block,
                sample_step: step,
                output_count: size as i32,
                min_output: 0,
            });
        }
        if cell_size % step != 0 {
            return None;
        }
        let min_cell = min_block.div_euclid(cell_size);
        let max_cell = max_block.div_euclid(cell_size);
        let min_sample_cell = min_cell - self.mode.samples_before();
        let max_sample_cell =
            max_cell + (self.mode.samples_after() - i32::from(exact && max_aligned)).max(0);
        let min_cell_relative = min_cell * cell_size - min_block;
        let (min_output, output_cell_size) = if step != 1 && size != 1 {
            if min_cell_relative % step != 0 {
                return None;
            }
            (min_cell_relative / step, cell_size / step)
        } else {
            (min_cell_relative, cell_size)
        };
        Some(AxisPlan {
            axis: Self {
                mode: self.mode,
                cell_size: output_cell_size,
            },
            exactly_aligned: false,
            sample_count: (max_sample_cell - min_sample_cell + 1) as usize,
            sample_min_block: min_sample_cell * cell_size,
            sample_step: cell_size,
            output_count: max_cell - min_cell + 1,
            min_output,
        })
    }

    fn coefficients(self) -> Vec<[f32; 4]> {
        (0..self.cell_size)
            .map(|i| self.mode.coefficients(i as f32 / self.cell_size as f32))
            .collect()
    }

    fn modify_range(self, input: (f32, f32)) -> (f32, f32) {
        self.coefficients()
            .into_iter()
            .map(|weights| {
                weights[..self.mode.sample_count()]
                    .iter()
                    .fold((0.0, 0.0), |sum, &weight| {
                        range::add(sum, range::mul((weight, weight), input))
                    })
            })
            .reduce(range::union)
            .unwrap_or(input)
    }
}

#[inline]
fn weigh(
    mode: UpscaleMode,
    weights: &[f32; 4],
    samples: &[f32],
    start: usize,
    stride: usize,
) -> f32 {
    match mode.sample_count() {
        1 => samples[start],
        2 => weights[0] * samples[start] + weights[1] * samples[start + stride],
        _ => {
            weights[0] * samples[start]
                + weights[1] * samples[start + stride]
                + weights[2] * samples[start + 2 * stride]
                + weights[3] * samples[start + 3 * stride]
        }
    }
}

const MAX_SAMPLES: usize = 4;

/// Java `PolymorphicUpscaler`, for the modes and cell shapes `Interpolated` does not cover.
pub struct Upscale {
    pub(crate) input_index: usize,
    axes: [UpscaleAxis; 3],
    min_value: f32,
    max_value: f32,
}

impl Upscale {
    #[must_use]
    pub fn new(input_index: usize, axes: [UpscaleAxis; 3], input: (f32, f32)) -> Self {
        let [x, y, z] = axes;
        let (min_value, max_value) = y.modify_range(x.modify_range(z.modify_range(input)));
        Self {
            input_index,
            axes,
            min_value,
            max_value,
        }
    }

    fn plan(&self, volume: &DensityVolume) -> Option<[AxisPlan; 3]> {
        let [x, y, z] = self.axes;
        Some([
            x.plan(volume.min_block_x, volume.size_x, volume.step_block_x)?,
            y.plan(volume.min_block_y, volume.size_y, volume.step_block_y)?,
            z.plan(volume.min_block_z, volume.size_z, volume.step_block_z)?,
        ])
    }

    fn sample_planned(
        &self,
        component_stack: &mut [ChunkNoiseFunctionComponent],
        buffer: &mut [f32],
        volume: &DensityVolume,
        plans: &[AxisPlan; 3],
    ) {
        let input = &mut component_stack[..=self.input_index];
        if plans.iter().all(|plan| plan.exactly_aligned) {
            ChunkNoiseFunctionComponent::sample_volume_from_stack(input, buffer, volume);
            return;
        }
        let [x, y, z] = plans;
        let cells = DensityVolume::new(
            x.sample_count,
            y.sample_count,
            z.sample_count,
            x.sample_min_block,
            y.sample_min_block,
            z.sample_min_block,
            x.sample_step,
            y.sample_step,
            z.sample_step,
        );
        let mut cell_values = DensityBuffer::acquire(&cells);
        ChunkNoiseFunctionComponent::sample_volume_from_stack(input, &mut cell_values, &cells);

        let weights = [
            x.axis.coefficients(),
            y.axis.coefficients(),
            z.axis.coefficients(),
        ];
        let count_x = x.axis.mode.sample_count();
        let count_y = y.axis.mode.sample_count();
        let count_z = z.axis.mode.sample_count();
        let mut samples = [0.0; MAX_SAMPLES * MAX_SAMPLES * MAX_SAMPLES];
        for cell_z in 0..z.output_count {
            for cell_x in 0..x.output_count {
                for cell_y in 0..y.output_count {
                    for offset_x in 0..count_x {
                        let sample_x = (cell_x as usize + offset_x).min(cells.size_x - 1);
                        for offset_z in 0..count_z {
                            let sample_z = (cell_z as usize + offset_z).min(cells.size_z - 1);
                            for offset_y in 0..count_y {
                                let sample_y = (cell_y as usize + offset_y).min(cells.size_y - 1);
                                samples[(offset_x * count_z + offset_z) * count_y + offset_y] =
                                    cell_values
                                        [cells.index_unchecked(sample_x, sample_y, sample_z)];
                            }
                        }
                    }
                    let origin = [
                        x.min_output + cell_x * x.axis.cell_size,
                        y.min_output + cell_y * y.axis.cell_size,
                        z.min_output + cell_z * z.axis.cell_size,
                    ];
                    Self::fill_cell(buffer, volume, plans, &weights, origin, &samples);
                }
            }
        }
    }

    fn fill_cell(
        buffer: &mut [f32],
        volume: &DensityVolume,
        [x, y, z]: &[AxisPlan; 3],
        [weights_x, weights_y, weights_z]: &[Vec<[f32; 4]>; 3],
        origin: [i32; 3],
        samples: &[f32],
    ) {
        let stride_z = y.axis.mode.sample_count();
        let stride_x = z.axis.mode.sample_count() * stride_z;
        let covered = |plan: &AxisPlan, origin: i32, size: usize| {
            (-origin).max(0)..plan.axis.cell_size.min(size as i32 - origin)
        };
        let mut samples_x = [0.0; MAX_SAMPLES * MAX_SAMPLES];
        let mut samples_z = [0.0; MAX_SAMPLES];
        for in_x in covered(x, origin[0], volume.size_x) {
            for (i, sample) in samples_x[..stride_x].iter_mut().enumerate() {
                *sample = weigh(x.axis.mode, &weights_x[in_x as usize], samples, i, stride_x);
            }
            for in_z in covered(z, origin[2], volume.size_z) {
                if z.axis.mode == UpscaleMode::InterpolateLinear
                    && y.axis.mode == UpscaleMode::NearestNeighbor
                {
                    let step = (samples_x[1] - samples_x[0]) * (1.0 / z.axis.cell_size as f32);
                    samples_z[0] = samples_x[0] + step * in_z as f32;
                } else {
                    for (i, sample) in samples_z[..stride_z].iter_mut().enumerate() {
                        *sample = weigh(
                            z.axis.mode,
                            &weights_z[in_z as usize],
                            &samples_x,
                            i,
                            stride_z,
                        );
                    }
                }
                let row = covered(y, origin[1], volume.size_y);
                let start = volume.index_unchecked(
                    (origin[0] + in_x) as usize,
                    (origin[1] + row.start) as usize,
                    (origin[2] + in_z) as usize,
                );
                let slots = &mut buffer[start..start + row.len()];
                match y.axis.mode {
                    UpscaleMode::NearestNeighbor => slots.fill(samples_z[0]),
                    UpscaleMode::InterpolateLinear => {
                        let step = (samples_z[1] - samples_z[0]) * (1.0 / y.axis.cell_size as f32);
                        for (slot, in_y) in slots.iter_mut().zip(row) {
                            *slot = samples_z[0] + step * in_y as f32;
                        }
                    }
                    mode => {
                        for (slot, in_y) in slots.iter_mut().zip(row) {
                            *slot = weigh(mode, &weights_y[in_y as usize], &samples_z, 0, 1);
                        }
                    }
                }
            }
        }
    }
}

impl NoiseFunctionComponentRange for Upscale {
    #[inline]
    fn min(&self) -> f32 {
        self.min_value
    }

    #[inline]
    fn max(&self) -> f32 {
        self.max_value
    }
}

impl StaticChunkNoiseFunctionComponentImpl for Upscale {
    fn sample(
        &self,
        component_stack: &mut [ChunkNoiseFunctionComponent],
        pos: &Vector3<i32>,
    ) -> f32 {
        let input = &mut component_stack[..=self.input_index];
        let [x, y, z] = self.axes;
        let in_cell = [
            pos.x.rem_euclid(x.cell_size),
            pos.y.rem_euclid(y.cell_size),
            pos.z.rem_euclid(z.cell_size),
        ];
        if self
            .axes
            .iter()
            .zip(in_cell)
            .all(|(axis, offset)| offset == 0 && axis.mode.exact_value_on_vertex())
        {
            return ChunkNoiseFunctionComponent::sample_from_stack(input, pos);
        }
        let cells = DensityVolume::new(
            x.mode.sample_count(),
            y.mode.sample_count(),
            z.mode.sample_count(),
            pos.x - in_cell[0] - x.mode.samples_before() * x.cell_size,
            pos.y - in_cell[1] - y.mode.samples_before() * y.cell_size,
            pos.z - in_cell[2] - z.mode.samples_before() * z.cell_size,
            x.cell_size,
            y.cell_size,
            z.cell_size,
        );
        let mut values = DensityBuffer::acquire(&cells);
        ChunkNoiseFunctionComponent::sample_volume_from_stack(input, &mut values, &cells);

        let weights = [
            x.mode.coefficients(in_cell[0] as f32 / x.cell_size as f32),
            y.mode.coefficients(in_cell[1] as f32 / y.cell_size as f32),
            z.mode.coefficients(in_cell[2] as f32 / z.cell_size as f32),
        ];
        let mut samples_x = [0.0; MAX_SAMPLES];
        let mut samples_z = [0.0; MAX_SAMPLES];
        let mut samples_y = [0.0; MAX_SAMPLES];
        for (offset_y, out_y) in samples_y[..cells.size_y].iter_mut().enumerate() {
            for (offset_z, out_z) in samples_z[..cells.size_z].iter_mut().enumerate() {
                for (offset_x, out_x) in samples_x[..cells.size_x].iter_mut().enumerate() {
                    *out_x = values[cells.index_unchecked(offset_x, offset_y, offset_z)];
                }
                *out_z = weigh(x.mode, &weights[0], &samples_x, 0, 1);
            }
            *out_y = weigh(z.mode, &weights[2], &samples_z, 0, 1);
        }
        weigh(y.mode, &weights[1], &samples_y, 0, 1)
    }

    fn sample_volume(
        &self,
        component_stack: &mut [ChunkNoiseFunctionComponent],
        buffer: &mut [f32],
        volume: &DensityVolume,
    ) {
        if let Some(plans) = self.plan(volume) {
            self.sample_planned(component_stack, buffer, volume, &plans);
            return;
        }
        let step_x = volume.step_block_x as usize;
        let step_y = volume.step_block_y as usize;
        let step_z = volume.step_block_z as usize;
        let block_volume = DensityVolume::with_block_step(
            (volume.size_x - 1) * step_x + 1,
            (volume.size_y - 1) * step_y + 1,
            (volume.size_z - 1) * step_z + 1,
            volume.min_block_x,
            volume.min_block_y,
            volume.min_block_z,
        );
        let mut blocks = DensityBuffer::acquire(&block_volume);
        // A block-step volume divides every cell, so its plan always exists.
        if let Some(plans) = self.plan(&block_volume) {
            self.sample_planned(component_stack, &mut blocks, &block_volume, &plans);
        }
        for z in 0..volume.size_z {
            for x in 0..volume.size_x {
                for y in 0..volume.size_y {
                    buffer[volume.index_unchecked(x, y, z)] =
                        blocks[block_volume.index_unchecked(x * step_x, y * step_y, z * step_z)];
                }
            }
        }
    }
}
