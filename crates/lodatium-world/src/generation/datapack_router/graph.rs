//! Interned density function graph. Equal subtrees share one node, so a function used by many
//! others is compiled, and cached per chunk, once.

use std::hash::{Hash, Hasher};
use std::mem::discriminant;
use std::rc::Rc;

use lodatium_data::noise_parameter::DoublePerlinNoiseParameters;
use lodatium_data::noise_router::{
    Axis, BaseNoiseFunctionComponent, BinaryData, BinaryOperation, ClampData, DistanceMetric,
    DistanceToPointData, FindTopSurfaceData, GradientData, InterpolatedNoiseSamplerData,
    LinearData, LinearOperation, NoiseData, RangeChoiceData, RoundingData, RoundingOperation,
    ShiftedNoiseData, SplinePoint, SplineRepr, Tiling, UnaryData, UnaryOperation, WrapperType,
};
use rustc_hash::FxHashMap;

use crate::generation::noise::router::density_function::math::round_to_integer;
use crate::generation::noise::router::density_function::upscale::{UpscaleAxis, UpscaleMode};
use crate::generation::noise::router::proto_noise_router::RouterComponent;

use super::leak;

const AXIS_X: u8 = 1;
const AXIS_Y: u8 = 2;
const AXIS_Z: u8 = 4;
const AXES_XZ: u8 = AXIS_X | AXIS_Z;
pub const AXES_ALL: u8 = AXIS_X | AXIS_Y | AXIS_Z;

const fn axis_bit(axis: Axis) -> u8 {
    match axis {
        Axis::X => AXIS_X,
        Axis::Y => AXIS_Y,
        Axis::Z => AXIS_Z,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct NodeId(usize);

/// Index into the noise table of the compile.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct NoiseId(pub usize);

/// Float compared by its bits.
#[derive(Clone, Copy)]
pub struct Bits<T>(pub T);

impl PartialEq for Bits<f32> {
    fn eq(&self, other: &Self) -> bool {
        self.0.to_bits() == other.0.to_bits()
    }
}

impl Eq for Bits<f32> {}

impl Hash for Bits<f32> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.to_bits().hash(state);
    }
}

impl PartialEq for Bits<f64> {
    fn eq(&self, other: &Self) -> bool {
        self.0.to_bits() == other.0.to_bits()
    }
}

impl Eq for Bits<f64> {}

impl Hash for Bits<f64> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.to_bits().hash(state);
    }
}

/// Fieldless generated enum compared by its variant; the generated types implement neither
/// `Eq` nor `Hash`.
#[derive(Clone, Copy)]
pub struct Variant<T>(pub T);

impl<T> PartialEq for Variant<T> {
    fn eq(&self, other: &Self) -> bool {
        discriminant(&self.0) == discriminant(&other.0)
    }
}

impl<T> Eq for Variant<T> {}

impl<T> Hash for Variant<T> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        discriminant(&self.0).hash(state);
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub enum Spline {
    Fixed(Bits<f32>),
    Curve {
        coordinate: NodeId,
        points: Vec<CurvePoint>,
    },
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub struct CurvePoint {
    pub location: Bits<f32>,
    pub value: Spline,
    pub derivative: Bits<f32>,
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub enum Node {
    Constant(Bits<f32>),
    Beardifier,
    EndIslands,
    Noise {
        noise: NoiseId,
        xz_scale: Bits<f64>,
        y_scale: Bits<f64>,
    },
    ShiftedNoise {
        noise: NoiseId,
        xz_scale: Bits<f64>,
        y_scale: Bits<f64>,
        shifts: [NodeId; 3],
    },
    ShiftA(NoiseId),
    ShiftB(NoiseId),
    OldBlendedNoise {
        xz_scale: Bits<f64>,
        y_scale: Bits<f64>,
        xz_factor: Bits<f64>,
        y_factor: Bits<f64>,
        smear_scale_multiplier: Bits<f64>,
    },
    Gradient {
        axis: Variant<Axis>,
        tiling: Variant<Tiling>,
        from_coordinate: i32,
        to_coordinate: i32,
        from_value: Bits<f32>,
        to_value: Bits<f32>,
    },
    DistanceToPoint {
        point: [i32; 3],
        metric: Variant<DistanceMetric>,
    },
    Linear {
        operation: Variant<LinearOperation>,
        argument: Bits<f32>,
        input: NodeId,
    },
    Unary {
        operation: Variant<UnaryOperation>,
        input: NodeId,
    },
    Binary {
        operation: Variant<BinaryOperation>,
        left: NodeId,
        right: NodeId,
    },
    Clamp {
        min: Bits<f32>,
        max: Bits<f32>,
        input: NodeId,
    },
    Lerp {
        alpha: NodeId,
        first: NodeId,
        second: NodeId,
    },
    Rounding {
        operation: Variant<RoundingOperation>,
        input: NodeId,
        multiple: NodeId,
    },
    Slice {
        axis: Variant<Axis>,
        coordinate: i32,
        input: NodeId,
    },
    RangeChoice {
        min_inclusive: Bits<f32>,
        max_exclusive: Bits<f32>,
        input: NodeId,
        when_in_range: NodeId,
        when_out_of_range: NodeId,
    },
    IntervalSelect {
        input: NodeId,
        thresholds: Vec<Bits<f32>>,
        functions: Vec<NodeId>,
    },
    Spline(Spline),
    Cache(NodeId),
    Upscale {
        input: NodeId,
        axes: [UpscaleAxis; 3],
    },
    FindTopSurface {
        density: NodeId,
        upper_bound: NodeId,
        lower_bound: i32,
        cell_height: i32,
    },
    DomainWarp {
        input: NodeId,
        offsets: [NodeId; 3],
    },
}

#[derive(Default)]
pub struct Graph {
    nodes: Vec<Rc<Node>>,
    ids: FxHashMap<Rc<Node>, NodeId>,
    axes: Vec<u8>,
    /// Per node, how many nodes the longest way down from it has.
    depths: Vec<usize>,
    /// Nodes whose inputs were already sliced by [`Self::slice_uniform_axes`].
    sliced: FxHashMap<NodeId, NodeId>,
}

impl Graph {
    pub fn add(&mut self, node: Node) -> NodeId {
        let node = self.fold(node);
        if let Some(&id) = self.ids.get(&node) {
            return id;
        }
        let axes = self.node_axes(&node);
        let depth = self.node_depth(&node);
        let id = NodeId(self.nodes.len());
        let node = Rc::new(node);
        self.nodes.push(node.clone());
        self.axes.push(axes);
        self.depths.push(depth);
        self.ids.insert(node, id);
        id
    }

    pub fn constant(&mut self, value: f32) -> NodeId {
        self.add(Node::Constant(Bits(value)))
    }

    #[must_use]
    pub fn constant_value(&self, id: NodeId) -> Option<f32> {
        match *self.nodes[id.0] {
            Node::Constant(Bits(value)) => Some(value),
            _ => None,
        }
    }

    /// How deep walking down from the function goes.
    #[must_use]
    pub fn depth(&self, id: NodeId) -> usize {
        self.depths[id.0]
    }

    fn node_depth(&self, node: &Node) -> usize {
        if let Node::Spline(spline) = node {
            return self.spline_depth(spline) + 1;
        }
        let mut inputs = 0;
        for_each_input(&mut node.clone(), &mut |id| {
            inputs = inputs.max(self.depth(*id));
        });
        inputs + 1
    }

    fn spline_depth(&self, spline: &Spline) -> usize {
        match spline {
            Spline::Fixed(_) => 0,
            Spline::Curve { coordinate, points } => {
                let values = points.iter().map(|point| self.spline_depth(&point.value));
                1 + values.fold(self.depth(*coordinate), usize::max)
            }
        }
    }

    /// Whether the function returns the same value for every Y.
    #[must_use]
    pub fn is_flat(&self, id: NodeId) -> bool {
        self.axes[id.0] & AXIS_Y == 0
    }

    pub fn linear(&mut self, operation: LinearOperation, argument: f32, input: NodeId) -> NodeId {
        self.add(Node::Linear {
            operation: Variant(operation),
            argument: Bits(argument),
            input,
        })
    }

    pub fn unary(&mut self, operation: UnaryOperation, input: NodeId) -> NodeId {
        self.add(Node::Unary {
            operation: Variant(operation),
            input,
        })
    }

    /// Follows the constant special cases of Java `BinaryFunction.compileSampler` and
    /// `PowFunction.compileSampler`.
    pub fn binary(&mut self, operation: BinaryOperation, left: NodeId, right: NodeId) -> NodeId {
        let left_value = self.constant_value(left);
        let right_value = self.constant_value(right);
        match operation {
            BinaryOperation::Add | BinaryOperation::Mul => {
                let linear = if matches!(operation, BinaryOperation::Add) {
                    LinearOperation::Add
                } else {
                    LinearOperation::Mul
                };
                if let Some(value) = left_value {
                    return self.linear(linear, value, right);
                }
                if let Some(value) = right_value {
                    return self.linear(linear, value, left);
                }
            }
            BinaryOperation::Sub if left_value.is_none() => {
                if let Some(value) = right_value {
                    return self.linear(LinearOperation::Add, -value, left);
                }
            }
            BinaryOperation::Div if left_value.is_none() => {
                if let Some(value) = right_value {
                    return self.linear(LinearOperation::Mul, 1.0 / value, left);
                }
            }
            BinaryOperation::Pow if left_value.is_none() => {
                if let Some(exponent) = right_value
                    && let Some(power) = self.simple_power(left, exponent.abs())
                {
                    return if exponent >= 0.0 {
                        power
                    } else {
                        self.reciprocal(power)
                    };
                }
            }
            _ => {}
        }
        self.add(Node::Binary {
            operation: Variant(operation),
            left,
            right,
        })
    }

    fn simple_power(&mut self, base: NodeId, exponent: f32) -> Option<NodeId> {
        let operation = if exponent == 0.5 {
            UnaryOperation::Sqrt
        } else if exponent == 1.0 {
            return Some(base);
        } else if exponent == 2.0 {
            UnaryOperation::Square
        } else if exponent == 3.0 {
            UnaryOperation::Cube
        } else {
            return None;
        };
        Some(self.unary(operation, base))
    }

    /// The generated `Invert` maps `-0.0` to positive infinity, unlike Java's `1.0F / x`.
    pub fn reciprocal(&mut self, input: NodeId) -> NodeId {
        let one = self.constant(1.0);
        self.add(Node::Binary {
            operation: Variant(BinaryOperation::Div),
            left: one,
            right: input,
        })
    }

    /// Resolves nodes whose inputs are constant.
    fn fold(&self, node: Node) -> Node {
        let constant = |value: f32| Node::Constant(Bits(value));
        let value = |id: NodeId| self.constant_value(id);
        match node {
            Node::Linear {
                operation,
                argument,
                input,
            } => value(input).map_or(node, |input| {
                constant(match operation.0 {
                    LinearOperation::Add => input + argument.0,
                    LinearOperation::Mul => input * argument.0,
                })
            }),
            Node::Unary { operation, input } => value(input).map_or(node, |input| {
                let data = UnaryData {
                    operation: operation.0,
                };
                constant(data.apply_density(input))
            }),
            Node::Binary {
                operation,
                left,
                right,
            } => match (value(left), value(right)) {
                (Some(left), Some(right)) => constant(match operation.0 {
                    BinaryOperation::Add => left + right,
                    BinaryOperation::Mul => left * right,
                    BinaryOperation::Min => left.min(right),
                    BinaryOperation::Max => left.max(right),
                    BinaryOperation::Sub => left - right,
                    BinaryOperation::Div => left / right,
                    BinaryOperation::Pow => f64::from(left).powf(f64::from(right)) as f32,
                }),
                _ => node,
            },
            Node::Clamp { min, max, input } => {
                value(input).map_or(node, |input| constant(input.clamp(min.0, max.0)))
            }
            Node::Lerp {
                alpha,
                first,
                second,
            } => match value(alpha) {
                Some(0.0) => (*self.nodes[first.0]).clone(),
                Some(1.0) => (*self.nodes[second.0]).clone(),
                _ => node,
            },
            Node::Rounding {
                operation,
                input,
                multiple,
            } => match (value(input), value(multiple)) {
                (Some(input), Some(multiple)) => constant(if multiple == 0.0 {
                    input
                } else {
                    round_to_integer(input / multiple, operation.0) * multiple
                }),
                _ => node,
            },
            Node::Cache(input) | Node::Slice { input, .. } => value(input).map_or(node, constant),
            Node::Spline(Spline::Fixed(value)) => Node::Constant(value),
            _ => node,
        }
    }

    fn node_axes(&self, node: &Node) -> u8 {
        let axes = |id: NodeId| self.axes[id.0];
        match node {
            Node::EndIslands | Node::ShiftA(_) | Node::ShiftB(_) => AXES_XZ,
            Node::Beardifier | Node::OldBlendedNoise { .. } | Node::DistanceToPoint { .. } => {
                AXES_ALL
            }
            Node::Gradient { axis, .. } => axis_bit(axis.0),
            Node::Noise {
                xz_scale, y_scale, ..
            } => noise_axes(xz_scale.0, y_scale.0),
            Node::ShiftedNoise {
                xz_scale,
                y_scale,
                shifts,
                ..
            } => shifts
                .iter()
                .fold(noise_axes(xz_scale.0, y_scale.0), |all, &id| all | axes(id)),
            Node::Slice { axis, input, .. } => axes(*input) & !axis_bit(axis.0),
            Node::FindTopSurface {
                density,
                upper_bound,
                ..
            } => (axes(*density) | axes(*upper_bound)) & !AXIS_Y,
            _ => {
                let mut all = 0;
                // Reading the ids from a copy avoids a second version of the big match below.
                for_each_input(&mut node.clone(), &mut |id| all |= axes(*id));
                all
            }
        }
    }

    /// Java `DensityFunctionCompiler.SliceUniformAxes`: pins the axes a function ignores but its
    /// user varies, so caches hold one layer instead of a whole volume.
    pub fn slice_uniform_axes(&mut self, id: NodeId, parent_axes: u8) -> NodeId {
        if matches!(*self.nodes[id.0], Node::Constant(_) | Node::Gradient { .. }) {
            return id;
        }
        let axes = self.axes[id.0];
        let sliced = if let Some(&sliced) = self.sliced.get(&id) {
            sliced
        } else {
            let mut node = (*self.nodes[id.0]).clone();
            if let Node::FindTopSurface {
                density,
                upper_bound,
                ..
            } = &mut node
            {
                *density = self.slice_uniform_axes(*density, axes | AXIS_Y);
                *upper_bound = self.slice_uniform_axes(*upper_bound, axes);
            } else {
                for_each_input(&mut node, &mut |input| {
                    *input = self.slice_uniform_axes(*input, axes);
                });
            }
            let sliced = self.add(node);
            self.sliced.insert(id, sliced);
            sliced
        };
        self.remove_axes(sliced, parent_axes & !axes)
    }

    fn remove_axes(&mut self, id: NodeId, axes: u8) -> NodeId {
        let mut removed = 0;
        let mut current = id;
        while let Node::Slice { axis, input, .. } = &*self.nodes[current.0] {
            removed |= axis_bit(axis.0);
            current = *input;
        }
        let mut result = id;
        for axis in [Axis::X, Axis::Z, Axis::Y] {
            if axes & !removed & axis_bit(axis) != 0 {
                result = self.add(Node::Slice {
                    axis: Variant(axis),
                    coordinate: 0,
                    input: result,
                });
            }
        }
        result
    }
}

fn noise_axes(xz_scale: f64, y_scale: f64) -> u8 {
    let mut axes = 0;
    if xz_scale != 0.0 {
        axes |= AXES_XZ;
    }
    if y_scale != 0.0 {
        axes |= AXIS_Y;
    }
    axes
}

fn for_each_input(node: &mut Node, f: &mut dyn FnMut(&mut NodeId)) {
    match node {
        Node::Constant(_)
        | Node::Beardifier
        | Node::EndIslands
        | Node::Noise { .. }
        | Node::ShiftA(_)
        | Node::ShiftB(_)
        | Node::OldBlendedNoise { .. }
        | Node::Gradient { .. }
        | Node::DistanceToPoint { .. } => {}
        Node::Linear { input, .. }
        | Node::Unary { input, .. }
        | Node::Clamp { input, .. }
        | Node::Slice { input, .. }
        | Node::Cache(input)
        | Node::Upscale { input, .. } => f(input),
        Node::ShiftedNoise { shifts, .. } => shifts.iter_mut().for_each(f),
        Node::Binary { left, right, .. } => {
            f(left);
            f(right);
        }
        Node::Lerp {
            alpha,
            first,
            second,
        } => {
            f(alpha);
            f(first);
            f(second);
        }
        Node::Rounding {
            input, multiple, ..
        } => {
            f(input);
            f(multiple);
        }
        Node::RangeChoice {
            input,
            when_in_range,
            when_out_of_range,
            ..
        } => {
            f(input);
            f(when_in_range);
            f(when_out_of_range);
        }
        Node::IntervalSelect {
            input, functions, ..
        } => {
            f(input);
            functions.iter_mut().for_each(f);
        }
        Node::Spline(spline) => for_each_spline_input(spline, f),
        Node::FindTopSurface {
            density,
            upper_bound,
            ..
        } => {
            f(density);
            f(upper_bound);
        }
        Node::DomainWarp { input, offsets } => {
            f(input);
            offsets.iter_mut().for_each(f);
        }
    }
}

fn for_each_spline_input(spline: &mut Spline, f: &mut dyn FnMut(&mut NodeId)) {
    if let Spline::Curve { coordinate, points } = spline {
        f(coordinate);
        for point in points {
            for_each_spline_input(&mut point.value, f);
        }
    }
}

/// Lays functions out as the indexed stack the chunk router evaluates.
pub struct StackBuilder<'a> {
    graph: &'a Graph,
    noises: &'a [DoublePerlinNoiseParameters],
    components: Vec<RouterComponent<'static>>,
    indices: FxHashMap<NodeId, usize>,
}

impl<'a> StackBuilder<'a> {
    #[must_use]
    pub fn new(graph: &'a Graph, noises: &'a [DoublePerlinNoiseParameters]) -> Self {
        Self {
            graph,
            noises,
            components: Vec::new(),
            indices: FxHashMap::default(),
        }
    }

    #[must_use]
    pub fn finish(self) -> Vec<RouterComponent<'static>> {
        self.components
    }

    const fn noise(&self, id: NoiseId) -> DoublePerlinNoiseParameters {
        copy_noise(&self.noises[id.0])
    }

    fn spline(&mut self, spline: &Spline) -> &'static SplineRepr {
        leak(match spline {
            Spline::Fixed(value) => SplineRepr::Fixed { value: value.0 },
            Spline::Curve { coordinate, points } => {
                let location_function_index = self.push(*coordinate);
                let points = points
                    .iter()
                    .map(|point| SplinePoint {
                        location: point.location.0,
                        value: self.spline(&point.value),
                        derivative: point.derivative.0,
                    })
                    .collect::<Vec<_>>();
                SplineRepr::Standard {
                    location_function_index,
                    points: points.leak(),
                }
            }
        })
    }

    /// Adds `id` and everything it reads, and returns its place in the stack.
    #[expect(clippy::too_many_lines)]
    pub fn push(&mut self, id: NodeId) -> usize {
        use BaseNoiseFunctionComponent as Base;

        if let Some(&index) = self.indices.get(&id) {
            return index;
        }
        let graph = self.graph;
        let base = match &*graph.nodes[id.0] {
            Node::Constant(value) => Base::Constant { value: value.0 },
            Node::Beardifier => Base::Beardifier,
            Node::EndIslands => Base::EndIslands,
            Node::Noise {
                noise,
                xz_scale,
                y_scale,
            } => Base::Noise {
                data: leak(NoiseData {
                    noise_id: self.noise(*noise),
                    xz_scale: xz_scale.0,
                    y_scale: y_scale.0,
                }),
            },
            Node::ShiftedNoise {
                noise,
                xz_scale,
                y_scale,
                shifts,
            } => Base::ShiftedNoise {
                shift_x_index: self.push(shifts[0]),
                shift_y_index: self.push(shifts[1]),
                shift_z_index: self.push(shifts[2]),
                data: leak(ShiftedNoiseData {
                    noise_id: self.noise(*noise),
                    xz_scale: xz_scale.0,
                    y_scale: y_scale.0,
                }),
            },
            Node::ShiftA(noise) => Base::ShiftA {
                noise_id: self.noise(*noise),
            },
            Node::ShiftB(noise) => Base::ShiftB {
                noise_id: self.noise(*noise),
            },
            Node::OldBlendedNoise {
                xz_scale,
                y_scale,
                xz_factor,
                y_factor,
                smear_scale_multiplier,
            } => Base::InterpolatedNoiseSampler {
                data: leak(InterpolatedNoiseSamplerData {
                    xz_scale: xz_scale.0,
                    y_scale: y_scale.0,
                    xz_factor: xz_factor.0,
                    y_factor: y_factor.0,
                    smear_scale_multiplier: smear_scale_multiplier.0,
                }),
            },
            Node::Gradient {
                axis,
                tiling,
                from_coordinate,
                to_coordinate,
                from_value,
                to_value,
            } => Base::Gradient {
                data: leak(GradientData {
                    axis: axis.0,
                    tiling: tiling.0,
                    from_coordinate: *from_coordinate,
                    to_coordinate: *to_coordinate,
                    from_value: from_value.0,
                    to_value: to_value.0,
                }),
            },
            Node::DistanceToPoint { point, metric } => Base::DistanceToPoint {
                data: leak(DistanceToPointData {
                    point: *point,
                    metric: metric.0,
                }),
            },
            Node::Linear {
                operation,
                argument,
                input,
            } => Base::Linear {
                input_index: self.push(*input),
                data: leak(LinearData {
                    operation: operation.0,
                    argument: argument.0,
                }),
            },
            Node::Unary { operation, input } => Base::Unary {
                input_index: self.push(*input),
                data: leak(UnaryData {
                    operation: operation.0,
                }),
            },
            Node::Binary {
                operation,
                left,
                right,
            } => Base::Binary {
                argument1_index: self.push(*left),
                argument2_index: self.push(*right),
                data: leak(BinaryData {
                    operation: operation.0,
                }),
            },
            Node::Clamp { min, max, input } => Base::Clamp {
                input_index: self.push(*input),
                data: leak(ClampData {
                    min_value: min.0,
                    max_value: max.0,
                }),
            },
            Node::Lerp {
                alpha,
                first,
                second,
            } => Base::Lerp {
                alpha_index: self.push(*alpha),
                first_index: self.push(*first),
                second_index: self.push(*second),
            },
            Node::Rounding {
                operation,
                input,
                multiple,
            } => Base::Rounding {
                input_index: self.push(*input),
                multiple_index: self.push(*multiple),
                data: leak(RoundingData {
                    operation: operation.0,
                }),
            },
            Node::Slice {
                axis,
                coordinate,
                input,
            } => Base::Slice {
                input_index: self.push(*input),
                axis: axis.0,
                coordinate: *coordinate,
            },
            Node::RangeChoice {
                min_inclusive,
                max_exclusive,
                input,
                when_in_range,
                when_out_of_range,
            } => Base::RangeChoice {
                input_index: self.push(*input),
                when_in_range_index: self.push(*when_in_range),
                when_out_range_index: self.push(*when_out_of_range),
                data: leak(RangeChoiceData {
                    min_inclusive: min_inclusive.0,
                    max_exclusive: max_exclusive.0,
                }),
            },
            Node::IntervalSelect {
                input,
                thresholds,
                functions,
            } => {
                let input_index = self.push(*input);
                let functions: Vec<usize> = functions.iter().map(|&id| self.push(id)).collect();
                let thresholds: Vec<f32> = thresholds.iter().map(|value| value.0).collect();
                Base::IntervalSelect {
                    input_index,
                    thresholds: thresholds.leak(),
                    functions_indices: functions.leak(),
                }
            }
            Node::Spline(spline) => Base::Spline {
                spline: self.spline(spline),
            },
            Node::Cache(input) => Base::Wrapper {
                input_index: self.push(*input),
                wrapper: WrapperType::Cache,
            },
            Node::Upscale { input, axes } => {
                let input_index = self.push(*input);
                let linear = |axis: UpscaleAxis| axis.mode == UpscaleMode::InterpolateLinear;
                let [x, y, z] = *axes;
                // Vanilla only uses this shape, and `Interpolated` is its verified fast path.
                if !(linear(x) && linear(y) && x == z) {
                    let axes = *axes;
                    return self.place(id, RouterComponent::Upscale { input_index, axes });
                }
                Base::Wrapper {
                    input_index,
                    wrapper: WrapperType::Interpolated {
                        cell_size_xz: x.cell_size,
                        cell_size_y: y.cell_size,
                    },
                }
            }
            Node::FindTopSurface {
                density,
                upper_bound,
                lower_bound,
                cell_height,
            } => Base::FindTopSurface {
                density_index: self.push(*density),
                upper_bound_index: self.push(*upper_bound),
                data: leak(FindTopSurfaceData {
                    lower_bound: *lower_bound,
                    cell_height: *cell_height,
                }),
            },
            Node::DomainWarp { input, offsets } => {
                let component = RouterComponent::DomainWarp {
                    input_index: self.push(*input),
                    offset_indices: offsets.map(|offset| self.push(offset)),
                    flat: graph.is_flat(*input),
                };
                return self.place(id, component);
            }
        };
        self.place(id, RouterComponent::Base(leak(base)))
    }

    fn place(&mut self, id: NodeId, component: RouterComponent<'static>) -> usize {
        let index = self.components.len();
        self.components.push(component);
        self.indices.insert(id, index);
        index
    }
}

/// The generated noise type is not `Clone`.
#[must_use]
pub const fn copy_noise(noise: &DoublePerlinNoiseParameters) -> DoublePerlinNoiseParameters {
    DoublePerlinNoiseParameters::new(
        noise.id,
        noise.first_octave,
        noise.amplitudes,
        noise.lo,
        noise.hi,
        noise.string_hash,
    )
}
