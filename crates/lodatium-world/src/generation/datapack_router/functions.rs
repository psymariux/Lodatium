//! Reads density function JSON into the graph, following the codecs in Java `DensityFunctions`
//! and accepting the pre-26.4 names.

use std::fmt;
use std::ops::RangeInclusive;

use lodatium_data::noise_parameter::DoublePerlinNoiseParameters;
use lodatium_data::noise_router::{
    Axis, BinaryOperation, DistanceMetric, LinearOperation, RoundingOperation, Tiling,
    UnaryOperation,
};
use lodatium_util::math::java_string_hash;
use rustc_hash::FxHashMap;
use serde_json::{Map, Value};

use crate::generation::datapack_worldgen::{DatapackWorldgenSnapshot, normalize_id};
use crate::generation::noise::router::density_function::upscale::{UpscaleAxis, UpscaleMode};

use super::graph::{Bits, CurvePoint, Graph, Node, NodeId, NoiseId, Spline, Variant};
use super::{CompileError, Result};

/// Java `DensityFunctions.MAX_REASONABLE_NOISE_VALUE`.
const MAX_REASONABLE_NOISE_VALUE: f32 = 1_000_000.0;
/// Java `DimensionType.MIN_Y` and `MAX_Y`.
pub const MIN_Y: i32 = -2032;
pub const MAX_Y: i32 = 2031;
const MAX_CELL_SIZE: i32 = 64;
const SHIFT_COORDINATE_FACTOR: f64 = 0.25;
const SHIFT_VALUE_FACTOR: f32 = 4.0;
/// Functions are read, laid out and sampled recursively. A debug build needs up to 6 KB for each
/// level, on top of the rules around it, and workers have a stack of 2 MB.
const MAX_DEPTH: usize = 192;
/// Input thresholds and rarities of the two pre-26.4 `weird_scaled_sampler` mappers.
const RARITY_TYPE_1: (&[f32], &[f32]) = (&[-0.5, 0.0, 0.5], &[0.75, 1.0, 1.5, 2.0]);
const RARITY_TYPE_2: (&[f32], &[f32]) = (&[-0.75, -0.5, 0.5, 0.75], &[0.5, 0.75, 1.0, 2.0, 3.0]);

/// What vertical anchors are measured from.
#[derive(Clone, Copy, Debug)]
pub struct VerticalAnchors {
    pub min_y: i32,
    pub height: i32,
    pub sea_level: i32,
}

impl VerticalAnchors {
    /// Java `VerticalAnchor.resolveY`.
    pub fn resolve(&self, json: &Value) -> Result<i32> {
        let offset = |name: &str| {
            json.get(name)
                .map(|value| integer_in(value, name, MIN_Y..=MAX_Y))
        };
        if let Some(y) = offset("absolute") {
            y
        } else if let Some(offset) = offset("above_bottom") {
            Ok(self.min_y + offset?)
        } else if let Some(offset) = offset("below_top") {
            Ok(self.min_y + self.height - 1 - offset?)
        } else if let Some(offset) = offset("relative_to_sea_level") {
            Ok(self.sea_level.wrapping_add(offset?))
        } else {
            Err(CompileError::new(format!("invalid vertical anchor {json}")))
        }
    }
}

pub fn integer(value: &Value, name: &str) -> Result<i32> {
    value
        .as_i64()
        .or_else(|| {
            // Packs also write whole numbers as `64.0`.
            let number = value.as_f64()?;
            (number.fract() == 0.0).then_some(number as i64)
        })
        .and_then(|number| i32::try_from(number).ok())
        .ok_or_else(|| CompileError::new(format!("`{name}` is not an integer: {value}")))
}

/// Java `Codec.intRange`.
pub fn integer_in(value: &Value, name: &str, range: RangeInclusive<i32>) -> Result<i32> {
    in_range(integer(value, name)?, name, &range)
}

pub fn number(value: &Value, name: &str) -> Result<f64> {
    value
        .as_f64()
        .ok_or_else(|| CompileError::new(format!("`{name}` is not a number: {value}")))
}

/// Java `Codec.floatRange`.
pub fn number_in(value: &Value, name: &str, range: RangeInclusive<f32>) -> Result<f32> {
    in_range(number(value, name)? as f32, name, &range)
}

fn in_range<T: PartialOrd + fmt::Display>(
    value: T,
    name: &str,
    range: &RangeInclusive<T>,
) -> Result<T> {
    if range.contains(&value) {
        Ok(value)
    } else {
        Err(CompileError::new(format!(
            "`{name}` is out of range: {value}"
        )))
    }
}

/// First of `names` present in `object`; later names are the pre-26.4 spellings.
pub fn field<'a>(object: &'a Map<String, Value>, names: &[&str]) -> Result<&'a Value> {
    names
        .iter()
        .find_map(|name| object.get(*name))
        .ok_or_else(|| CompileError::new(format!("missing field `{}`", names[0])))
}

pub fn text<'a>(object: &'a Map<String, Value>, names: &[&str]) -> Result<&'a str> {
    let value = field(object, names)?;
    value
        .as_str()
        .ok_or_else(|| CompileError::new(format!("`{}` is not a string: {value}", names[0])))
}

pub fn boolean(object: &Map<String, Value>, name: &str) -> Result<bool> {
    let value = field(object, &[name])?;
    value
        .as_bool()
        .ok_or_else(|| CompileError::new(format!("`{name}` is not a boolean: {value}")))
}

pub fn strip_minecraft(id: &str) -> &str {
    id.strip_prefix("minecraft:").unwrap_or(id)
}

/// The two halves of a name's md5, which seed its xoroshiro random like `split_string` does.
#[must_use]
pub fn half_hashes(name: &str) -> (u64, u64) {
    let hash = u128::from_be_bytes(md5::compute(name.as_bytes()).0);
    ((hash >> 64) as u64, hash as u64)
}

/// Java `DensityFunctions.NOISE_VALUE_CODEC`.
fn noise_value(value: &Value, name: &str) -> Result<f32> {
    number_in(
        value,
        name,
        -MAX_REASONABLE_NOISE_VALUE..=MAX_REASONABLE_NOISE_VALUE,
    )
}

pub struct Compiler<'a> {
    pub snapshot: &'a DatapackWorldgenSnapshot,
    pub anchors: VerticalAnchors,
    /// Cell size of a pre-26.4 `interpolated` without its own, from the old `noise.size_*`.
    pub old_cell_size: (i32, i32),
    pub graph: Graph,
    pub noises: Vec<DoublePerlinNoiseParameters>,
    noise_ids: FxHashMap<String, NoiseId>,
    functions: FxHashMap<String, NodeId>,
    /// References being read, so a cycle is reported instead of followed.
    active: Vec<String>,
    depth: usize,
}

impl<'a> Compiler<'a> {
    #[must_use]
    pub fn new(
        snapshot: &'a DatapackWorldgenSnapshot,
        anchors: VerticalAnchors,
        old_cell_size: (i32, i32),
    ) -> Self {
        Self {
            snapshot,
            anchors,
            old_cell_size,
            graph: Graph::default(),
            noises: Vec::new(),
            noise_ids: FxHashMap::default(),
            functions: FxHashMap::default(),
            active: Vec::new(),
            depth: 0,
        }
    }

    /// The noise a datapack or vanilla defines as `raw_id`.
    pub fn noise(&mut self, raw_id: &str) -> Result<NoiseId> {
        let id = normalize_id(raw_id);
        if let Some(&noise) = self.noise_ids.get(&id) {
            return Ok(noise);
        }
        let vanilla = id
            .starts_with("minecraft:")
            .then(|| DoublePerlinNoiseParameters::id_to_parameters(&id))
            .flatten();
        // The id picks the special nether climate noises, so vanilla names keep theirs.
        let raw = vanilla.map_or(
            DoublePerlinNoiseParameters::COUNT + self.noises.len(),
            |noise| noise.id,
        );
        let (first_octave, amplitudes) = if let Some(noise) = self.snapshot.get_noise_params(&id) {
            let amplitudes: &'static [f64] = noise.amplitudes.clone().leak();
            (noise.first_octave, amplitudes)
        } else if let Some(noise) = vanilla {
            (noise.first_octave, noise.amplitudes)
        } else {
            return Err(CompileError::new(format!("unknown noise `{id}`")));
        };
        let (lo, hi) = half_hashes(&id);
        let noise = NoiseId(self.noises.len());
        self.noises.push(DoublePerlinNoiseParameters::new(
            raw,
            first_octave,
            amplitudes,
            lo,
            hi,
            java_string_hash(&id),
        ));
        self.noise_ids.insert(id, noise);
        Ok(noise)
    }

    /// Runs `read` one level deeper.
    fn nested<T>(&mut self, read: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        if self.depth == MAX_DEPTH {
            return Err(CompileError::new("functions are nested too deeply"));
        }
        self.depth += 1;
        let result = read(self);
        self.depth -= 1;
        result
    }

    pub fn function(&mut self, json: &Value) -> Result<NodeId> {
        let node = self.nested(|this| match json {
            Value::Number(_) => {
                noise_value(json, "constant").map(|value| this.graph.constant(value))
            }
            Value::String(id) => this.reference(id),
            Value::Object(object) => this.object(object),
            _ => Err(CompileError::new(format!(
                "invalid density function {json}"
            ))),
        })?;
        // A function that was read before adds levels the reader does not go through again.
        if self.graph.depth(node) > MAX_DEPTH {
            return Err(CompileError::new("functions are nested too deeply"));
        }
        Ok(node)
    }

    pub fn reference(&mut self, raw_id: &str) -> Result<NodeId> {
        let id = normalize_id(raw_id);
        if let Some(&node) = self.functions.get(&id) {
            return Ok(node);
        }
        if self.active.contains(&id) {
            return Err(CompileError::new(format!(
                "density function `{id}` refers to itself"
            )));
        }
        let snapshot = self.snapshot;
        let Some(json) = snapshot.get_density_function(&id) else {
            return Err(CompileError::new(format!(
                "unknown density function `{id}`"
            )));
        };
        self.active.push(id.clone());
        let node = self
            .function(json)
            .map_err(|error| error.within("density function", &id));
        self.active.pop();
        let node = node?;
        self.functions.insert(id, node);
        Ok(node)
    }

    fn input(&mut self, object: &Map<String, Value>, names: &[&str]) -> Result<NodeId> {
        self.function(field(object, names)?)
    }

    fn optional_input(
        &mut self,
        object: &Map<String, Value>,
        name: &str,
        default: f32,
    ) -> Result<NodeId> {
        match object.get(name) {
            Some(json) => self.function(json),
            None => Ok(self.graph.constant(default)),
        }
    }

    #[expect(clippy::too_many_lines)]
    fn object(&mut self, object: &Map<String, Value>) -> Result<NodeId> {
        let kind = strip_minecraft(text(object, &["type"])?);
        let node = match kind {
            "constant" => {
                let value = field(object, &["value", "argument"])?;
                return Ok(self.graph.constant(noise_value(value, "value")?));
            }
            // Chunks next to old terrain are not blended, which leaves these at their defaults.
            "blend_alpha" => return Ok(self.graph.constant(1.0)),
            "blend_offset" => return Ok(self.graph.constant(0.0)),
            "blend_density" => return self.input(object, &["input", "argument"]),
            "beardifier" => Node::Beardifier,
            "end_outer_islands" | "end_islands" => Node::EndIslands,
            "noise" | "shifted_noise" => self.noise_function(object)?,
            "shift_a" => Node::ShiftA(self.noise(text(object, &["noise", "argument"])?)?),
            "shift_b" => Node::ShiftB(self.noise(text(object, &["noise", "argument"])?)?),
            "shift" => {
                let noise = self.noise(text(object, &["noise", "argument"])?)?;
                let offset = self.graph.add(Node::Noise {
                    noise,
                    xz_scale: Bits(SHIFT_COORDINATE_FACTOR),
                    y_scale: Bits(SHIFT_COORDINATE_FACTOR),
                });
                return Ok(self
                    .graph
                    .linear(LinearOperation::Mul, SHIFT_VALUE_FACTOR, offset));
            }
            "old_blended_noise" => {
                let scale = |name: &str| number(field(object, &[name])?, name).map(Bits);
                Node::OldBlendedNoise {
                    xz_scale: scale("xz_scale")?,
                    y_scale: scale("y_scale")?,
                    xz_factor: scale("xz_factor")?,
                    y_factor: scale("y_factor")?,
                    smear_scale_multiplier: scale("smear_scale_multiplier")?,
                }
            }
            "gradient" => {
                self.gradient(object, axis(object)?, "from_coordinate", "to_coordinate")?
            }
            "y_clamped_gradient" => self.gradient(object, Axis::Y, "from_y", "to_y")?,
            "distance_to_point" => distance_to_point(object)?,
            "abs" | "square" | "cube" | "sqrt" | "half_negative" | "quarter_negative"
            | "negate" | "squeeze" | "log" | "sign" | "reciprocal" | "invert" => {
                let input = self.input(object, &["input", "argument"])?;
                let operation = match kind {
                    "abs" => UnaryOperation::Abs,
                    "square" => UnaryOperation::Square,
                    "cube" => UnaryOperation::Cube,
                    "sqrt" => UnaryOperation::Sqrt,
                    "half_negative" => UnaryOperation::HalfNegative,
                    "quarter_negative" => UnaryOperation::QuarterNegative,
                    "negate" => UnaryOperation::Negate,
                    "squeeze" => UnaryOperation::Squeeze,
                    "log" => UnaryOperation::Log,
                    "sign" => UnaryOperation::Sign,
                    _ => return Ok(self.graph.reciprocal(input)),
                };
                return Ok(self.graph.unary(operation, input));
            }
            "add" | "sub" | "mul" | "div" | "min" | "max" | "pow" => {
                let (left, right, operation) = match kind {
                    "add" => ("left", "right", BinaryOperation::Add),
                    "sub" => ("left", "right", BinaryOperation::Sub),
                    "mul" => ("left", "right", BinaryOperation::Mul),
                    "div" => ("left", "right", BinaryOperation::Div),
                    "min" => ("left", "right", BinaryOperation::Min),
                    "max" => ("left", "right", BinaryOperation::Max),
                    _ => ("base", "exponent", BinaryOperation::Pow),
                };
                let left = self.input(object, &[left, "argument1"])?;
                let right = self.input(object, &[right, "argument2"])?;
                return Ok(self.graph.binary(operation, left, right));
            }
            "floor" | "round" | "ceil" | "truncate" => Node::Rounding {
                operation: Variant(match kind {
                    "floor" => RoundingOperation::Floor,
                    "round" => RoundingOperation::Round,
                    "ceil" => RoundingOperation::Ceil,
                    _ => RoundingOperation::Truncate,
                }),
                input: self.input(object, &["input", "argument"])?,
                multiple: self.optional_input(object, "multiple", 1.0)?,
            },
            "lerp" => Node::Lerp {
                alpha: self.input(object, &["alpha"])?,
                first: self.input(object, &["first"])?,
                second: self.input(object, &["second"])?,
            },
            "clamp" => {
                let min = noise_value(field(object, &["min", "min_value"])?, "min")?;
                let max = noise_value(field(object, &["max", "max_value"])?, "max")?;
                if min > max {
                    return Err(CompileError::new(format!(
                        "clamp min {min} is above max {max}"
                    )));
                }
                Node::Clamp {
                    min: Bits(min),
                    max: Bits(max),
                    input: self.input(object, &["input", "argument"])?,
                }
            }
            "range_choice" => Node::RangeChoice {
                min_inclusive: Bits(noise_value(
                    field(object, &["min_inclusive"])?,
                    "min_inclusive",
                )?),
                max_exclusive: Bits(noise_value(
                    field(object, &["max_exclusive"])?,
                    "max_exclusive",
                )?),
                input: self.input(object, &["input", "argument"])?,
                when_in_range: self.input(object, &["when_in_range"])?,
                when_out_of_range: self.input(object, &["when_out_of_range"])?,
            },
            "interval_select" => self.interval_select(object)?,
            "spline" => Node::Spline(self.spline(field(object, &["spline"])?)?),
            // Before 26.4 this one was only sampled at y=0.
            "flat_cache" | "cache_flat" => {
                let input = self.input(object, &["input", "argument"])?;
                let flat = if self.graph.is_flat(input) {
                    input
                } else {
                    self.graph.add(Node::Slice {
                        axis: Variant(Axis::Y),
                        coordinate: 0,
                        input,
                    })
                };
                Node::Cache(flat)
            }
            "cache" | "cache_2d" | "cache_once" | "cache_all_in_cell" => {
                let input = self.input(object, &["input", "argument"])?;
                Node::Cache(input)
            }
            "upscale" => {
                let input = self.input(object, &["input", "argument"])?;
                Node::Upscale {
                    input,
                    axes: [
                        upscale_axis(object, "x")?,
                        upscale_axis(object, "y")?,
                        upscale_axis(object, "z")?,
                    ],
                }
            }
            "interpolated" => self.interpolated(object)?,
            "slice" => Node::Slice {
                axis: Variant(axis(object)?),
                coordinate: integer(field(object, &["coordinate"])?, "coordinate")?,
                input: self.input(object, &["input", "argument"])?,
            },
            "find_top_surface" => {
                let limited = |name: &str, range: RangeInclusive<i32>| {
                    integer_in(field(object, &[name])?, name, range)
                };
                Node::FindTopSurface {
                    density: self.input(object, &["density"])?,
                    upper_bound: self.input(object, &["upper_bound"])?,
                    lower_bound: limited("lower_bound", MIN_Y * 2..=MAX_Y * 2)?,
                    cell_height: limited("cell_height", 1..=i32::MAX)?,
                }
            }
            "domain_warp" => {
                if !["offset_x", "offset_y", "offset_z"]
                    .iter()
                    .any(|name| object.contains_key(*name))
                {
                    return Err(CompileError::new("domain_warp needs at least one offset"));
                }
                Node::DomainWarp {
                    input: self.input(object, &["input", "argument"])?,
                    offsets: [
                        self.optional_input(object, "offset_x", 0.0)?,
                        self.optional_input(object, "offset_y", 0.0)?,
                        self.optional_input(object, "offset_z", 0.0)?,
                    ],
                }
            }
            "weird_scaled_sampler" => self.weird_scaled_sampler(object)?,
            _ => {
                return Err(CompileError::new(format!(
                    "unknown density function type `{kind}`"
                )));
            }
        };
        Ok(self.graph.add(node))
    }

    fn noise_function(&mut self, object: &Map<String, Value>) -> Result<Node> {
        let noise = self.noise(text(object, &["noise"])?)?;
        let xz_scale = Bits(number(field(object, &["xz_scale"])?, "xz_scale")?);
        let y_scale = Bits(number(field(object, &["y_scale"])?, "y_scale")?);
        let shifts = [
            self.optional_input(object, "shift_x", 0.0)?,
            self.optional_input(object, "shift_y", 0.0)?,
            self.optional_input(object, "shift_z", 0.0)?,
        ];
        let unshifted = shifts
            .iter()
            .all(|&shift| self.graph.constant_value(shift) == Some(0.0));
        Ok(if unshifted {
            Node::Noise {
                noise,
                xz_scale,
                y_scale,
            }
        } else {
            Node::ShiftedNoise {
                noise,
                xz_scale,
                y_scale,
                shifts,
            }
        })
    }

    fn gradient(
        &self,
        object: &Map<String, Value>,
        axis: Axis,
        from: &str,
        to: &str,
    ) -> Result<Node> {
        let coordinate = |name: &str| {
            let json = field(object, &[name])?;
            if json.is_object() {
                if !matches!(axis, Axis::Y) {
                    return Err(CompileError::new("only the y axis has vertical anchors"));
                }
                self.anchors.resolve(json)
            } else {
                integer(json, name)
            }
        };
        let from_coordinate = coordinate(from)?;
        let mut to_coordinate = coordinate(to)?;
        // Two different anchors may still resolve to the same height.
        if from_coordinate == to_coordinate {
            if object[from] == object[to] {
                return Err(CompileError::new(format!(
                    "`{from}` cannot be equal to `{to}`"
                )));
            }
            to_coordinate = from_coordinate.wrapping_add(1);
        }
        let tiling = match object.get("tiling").map(|tiling| (tiling, tiling.as_str())) {
            None | Some((_, Some("clamp_to_edge"))) => Tiling::ClampToEdge,
            Some((_, Some("repeat"))) => Tiling::Repeat,
            Some((_, Some("mirrored_repeat"))) => Tiling::MirroredRepeat,
            Some((tiling, _)) => {
                return Err(CompileError::new(format!(
                    "unknown gradient tiling {tiling}"
                )));
            }
        };
        Ok(Node::Gradient {
            axis: Variant(axis),
            tiling: Variant(tiling),
            from_coordinate,
            to_coordinate,
            from_value: Bits(noise_value(field(object, &["from_value"])?, "from_value")?),
            to_value: Bits(noise_value(field(object, &["to_value"])?, "to_value")?),
        })
    }

    fn interval_select(&mut self, object: &Map<String, Value>) -> Result<Node> {
        let input = self.input(object, &["input"])?;
        let list = |name: &str| {
            field(object, &[name])?
                .as_array()
                .ok_or_else(|| CompileError::new(format!("`{name}` is not a list")))
        };
        let thresholds = list("thresholds")?
            .iter()
            .map(|threshold| noise_value(threshold, "thresholds").map(Bits))
            .collect::<Result<Vec<_>>>()?;
        let functions = list("functions")?
            .iter()
            .map(|function| self.function(function))
            .collect::<Result<Vec<_>>>()?;
        if functions.len() < 2 || thresholds.len() != functions.len() - 1 {
            return Err(CompileError::new(format!(
                "{} functions need one threshold between each two, got {}",
                functions.len(),
                thresholds.len()
            )));
        }
        if !thresholds.is_sorted_by(|a, b| a.0 <= b.0) {
            return Err(CompileError::new("`thresholds` must be in ascending order"));
        }
        Ok(Node::IntervalSelect {
            input,
            thresholds,
            functions,
        })
    }

    fn spline(&mut self, json: &Value) -> Result<Spline> {
        if json.is_number() {
            return Ok(Spline::Fixed(Bits(number(json, "value")? as f32)));
        }
        let object = json
            .as_object()
            .ok_or_else(|| CompileError::new(format!("invalid spline {json}")))?;
        let coordinate = self.input(object, &["coordinate"])?;
        let points = field(object, &["points"])?
            .as_array()
            .filter(|points| !points.is_empty())
            .ok_or_else(|| CompileError::new("a spline needs at least one point"))?
            .iter()
            .map(|point| {
                let point = point
                    .as_object()
                    .ok_or_else(|| CompileError::new(format!("invalid spline point {point}")))?;
                let value = |name: &str| {
                    number(field(point, &[name])?, name).map(|value| Bits(value as f32))
                };
                Ok(CurvePoint {
                    location: value("location")?,
                    value: self.nested(|this| this.spline(field(point, &["value"])?))?,
                    derivative: value("derivative")?,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(Spline::Curve { coordinate, points })
    }

    /// Pre-26.4 cell interpolation, now `upscale`.
    fn interpolated(&mut self, object: &Map<String, Value>) -> Result<Node> {
        let input = self.input(object, &["input", "argument"])?;
        let size = |name: &str, default: i32| {
            let size = object
                .get(name)
                .map_or(Ok(default), |size| integer(size, name))?;
            check_cell_size(size)
        };
        let axis = |cell_size: i32| UpscaleAxis {
            mode: UpscaleMode::InterpolateLinear,
            cell_size,
        };
        let xz = axis(size("cell_size_xz", self.old_cell_size.0)?);
        let y = axis(size("cell_size_y", self.old_cell_size.1)?);
        Ok(Node::Upscale {
            input,
            axes: [xz, y, xz],
        })
    }

    /// `rarity * abs(noise(position / rarity))`, with the rarity chosen by the input.
    fn weird_scaled_sampler(&mut self, object: &Map<String, Value>) -> Result<Node> {
        let input = self.input(object, &["input"])?;
        let noise = self.noise(text(object, &["noise"])?)?;
        let (thresholds, rarities) = match text(object, &["rarity_value_mapper"])? {
            "type_1" => RARITY_TYPE_1,
            "type_2" => RARITY_TYPE_2,
            mapper => {
                return Err(CompileError::new(format!(
                    "unknown rarity_value_mapper `{mapper}`"
                )));
            }
        };
        let functions = rarities
            .iter()
            .map(|&rarity| {
                let scale = Bits(1.0 / f64::from(rarity));
                let sampled = self.graph.add(Node::Noise {
                    noise,
                    xz_scale: scale,
                    y_scale: scale,
                });
                let distance = self.graph.unary(UnaryOperation::Abs, sampled);
                self.graph.linear(LinearOperation::Mul, rarity, distance)
            })
            .collect();
        Ok(Node::IntervalSelect {
            input,
            thresholds: thresholds.iter().copied().map(Bits).collect(),
            functions,
        })
    }
}

fn axis(object: &Map<String, Value>) -> Result<Axis> {
    match text(object, &["axis"])? {
        "x" => Ok(Axis::X),
        "y" => Ok(Axis::Y),
        "z" => Ok(Axis::Z),
        axis => Err(CompileError::new(format!("unknown axis `{axis}`"))),
    }
}

fn distance_to_point(object: &Map<String, Value>) -> Result<Node> {
    let point = field(object, &["point"])?;
    let coordinates = point
        .as_array()
        .filter(|coordinates| coordinates.len() == 3)
        .ok_or_else(|| CompileError::new(format!("invalid point {point}")))?;
    let metric = match text(object, &["metric"])? {
        "euclidean" => DistanceMetric::Euclidean,
        "euclidean_squared" => DistanceMetric::EuclideanSquared,
        "manhattan" => DistanceMetric::Manhattan,
        "chebyshev" => DistanceMetric::Chebyshev,
        metric => {
            return Err(CompileError::new(format!(
                "unknown distance metric `{metric}`"
            )));
        }
    };
    Ok(Node::DistanceToPoint {
        point: [
            integer(&coordinates[0], "point")?,
            integer(&coordinates[1], "point")?,
            integer(&coordinates[2], "point")?,
        ],
        metric: Variant(metric),
    })
}

fn check_cell_size(size: i32) -> Result<i32> {
    if (1..=MAX_CELL_SIZE).contains(&size) {
        Ok(size)
    } else {
        Err(CompileError::new(format!(
            "cell size {size} is out of range"
        )))
    }
}

fn upscale_axis(object: &Map<String, Value>, name: &str) -> Result<UpscaleAxis> {
    let axis = field(object, &[name])?
        .as_object()
        .ok_or_else(|| CompileError::new(format!("invalid upscale axis `{name}`")))?;
    let mode = match text(axis, &["mode"])? {
        "nearest_neighbor" => UpscaleMode::NearestNeighbor,
        "interpolate_linear" => UpscaleMode::InterpolateLinear,
        "interpolate_cosine" => UpscaleMode::InterpolateCosine,
        "interpolate_cubic" => UpscaleMode::InterpolateCubic,
        "b_spline_cubic" => UpscaleMode::BSplineCubic,
        mode => return Err(CompileError::new(format!("unknown upscale mode `{mode}`"))),
    };
    Ok(UpscaleAxis {
        mode,
        cell_size: check_cell_size(integer(field(axis, &["cell_size"])?, "cell_size")?)?,
    })
}
