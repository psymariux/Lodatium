//! Reads material rule and condition JSON into the generated rule types, following the codecs in
//! Java `MaterialRules`.

use lodatium_data::biome::Biome;
use lodatium_data::material_rule::{
    AboveYMaterialCondition, BadLandsMaterialRule, BiomeMaterialCondition, BlockMaterialRule,
    ConditionMaterialRule, HoleMaterialCondition, MaterialCondition, MaterialRule,
    NoiseThresholdMaterialCondition, NotMaterialCondition, OreVeinMaterialRule,
    SequenceMaterialRule, StoneDepthMaterialCondition, SurfaceMaterialCondition,
    VerticalGradientMaterialCondition, WaterMaterialCondition,
};
use lodatium_data::tag::RegistryKey;
use lodatium_data::{Block, BlockState};
use lodatium_util::math::java_string_hash;
use lodatium_util::math::vertical_surface_type::VerticalSurfaceType;
use lodatium_util::y_offset::{Absolute, YOffset};
use rustc_hash::FxHashMap;
use serde_json::{Map, Value, json};

use crate::biome::datapack::resolve_biome_id;
use crate::generation::datapack_worldgen::{normalize_id, parse_block_state_json};
use crate::generation::surface::{BiomeTable, NOISE_THRESHOLD_3D};

use super::functions::{
    Compiler, boolean, field, half_hashes, integer, integer_in, number, number_in, strip_minecraft,
    text,
};
use super::graph::{NodeId, copy_noise};
use super::{CompileError, Result, leak};

/// Rules are read and applied recursively, like functions.
const MAX_DEPTH: usize = 128;

/// Density, richness and filler gap of one ore vein rule.
pub type VeinFunctions = [NodeId; 3];

pub struct MaterialCompiler<'c, 'a> {
    functions: &'c mut Compiler<'a>,
    biomes: &'static BiomeTable,
    /// Rules already read, with the levels each has below it.
    rules: FxHashMap<String, (&'static MaterialRule, usize)>,
    active: Vec<String>,
    depth: usize,
    /// Deepest level reached inside of the rule being read.
    deepest: usize,
    pub veins: Vec<VeinFunctions>,
    /// Java hash of every vertical gradient's random name, by the first half of its md5.
    pub gradient_hashes: FxHashMap<u64, i32>,
}

/// A rule placing `state` everywhere.
pub const fn block_rule(state: &'static BlockState) -> MaterialRule {
    MaterialRule::Block(BlockMaterialRule {
        result_state: state,
    })
}

/// The generated rule has no field for its functions, so `min_y` holds the slot of a datapack
/// vein. Such a vein limits its height through its density.
#[must_use]
pub const fn vein_slot(rule: &OreVeinMaterialRule) -> usize {
    rule.min_y as usize
}

impl<'c, 'a> MaterialCompiler<'c, 'a> {
    #[must_use]
    pub fn new(functions: &'c mut Compiler<'a>, biomes: &'static BiomeTable) -> Self {
        Self {
            functions,
            biomes,
            rules: FxHashMap::default(),
            active: Vec::new(),
            depth: 0,
            deepest: 0,
            veins: Vec::new(),
            gradient_hashes: FxHashMap::default(),
        }
    }

    fn reach(&mut self, level: usize) -> Result<()> {
        if level > MAX_DEPTH {
            return Err(CompileError::new("material rules are nested too deeply"));
        }
        self.deepest = self.deepest.max(level);
        Ok(())
    }

    /// Runs `read` one level deeper, with `id` marked as being read.
    fn nested<T>(
        &mut self,
        id: Option<(&str, &str)>,
        read: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        self.reach(self.depth + 1)?;
        if let Some((kind, id)) = id {
            let key = format!("{kind} `{id}`");
            if self.active.contains(&key) {
                return Err(CompileError::new(format!("{key} refers to itself")));
            }
            self.active.push(key);
        }
        self.depth += 1;
        let result = read(self);
        self.depth -= 1;
        if let Some((kind, id)) = id {
            self.active.pop();
            return result.map_err(|error| error.within(kind, id));
        }
        result
    }

    fn shared_rule(&mut self, json: &Value) -> Result<&'static MaterialRule> {
        let Some(raw_id) = json.as_str() else {
            return Ok(leak(self.rule(json)?));
        };
        let id = normalize_id(raw_id);
        if let Some(&(rule, levels)) = self.rules.get(&id) {
            self.reach(self.depth + levels)?;
            return Ok(rule);
        }
        let snapshot = self.functions.snapshot;
        let Some(json) = snapshot.get_material_rule(&id) else {
            return Err(CompileError::new(format!("unknown material rule `{id}`")));
        };
        let outer = std::mem::replace(&mut self.deepest, self.depth);
        let rule = self.nested(Some(("material rule", &id)), |this| this.shared_rule(json))?;
        self.rules.insert(id, (rule, self.deepest - self.depth));
        self.deepest = self.deepest.max(outer);
        Ok(rule)
    }

    pub fn rule(&mut self, json: &Value) -> Result<MaterialRule> {
        if json.is_string() {
            return Ok(match self.shared_rule(json)? {
                MaterialRule::Block(block) => block_rule(block.result_state),
                MaterialRule::Sequence(rules) => MaterialRule::Sequence(SequenceMaterialRule {
                    sequence: rules.sequence,
                }),
                rule => MaterialRule::Sequence(SequenceMaterialRule {
                    sequence: std::slice::from_ref(rule),
                }),
            });
        }
        let object = object(json, "material rule")?;
        self.nested(None, |this| {
            match strip_minecraft(text(object, &["type"])?) {
                "block" => Ok(block_rule(block_state(object, "result_state")?)),
                "bandlands" => Ok(MaterialRule::Badlands(BadLandsMaterialRule)),
                "sequence" => {
                    let sequence = field(object, &["sequence"])?
                        .as_array()
                        .ok_or_else(|| CompileError::new("`sequence` is not a list"))?
                        .iter()
                        .map(|rule| this.rule(rule))
                        .collect::<Result<Vec<_>>>()?
                        .leak();
                    Ok(MaterialRule::Sequence(SequenceMaterialRule { sequence }))
                }
                "condition" => Ok(MaterialRule::Condition(ConditionMaterialRule {
                    if_true: this.condition(field(object, &["if_true"])?)?,
                    then_run: this.shared_rule(field(object, &["then_run"])?)?,
                })),
                "ore_vein" => {
                    let chance = field(object, &["raw_ore_chance"])?;
                    let chance = number_in(chance, "raw_ore_chance", 0.0..=1.0)?;
                    let functions = [
                        this.functions.function(field(object, &["density"])?)?,
                        this.functions.function(field(object, &["richness"])?)?,
                        this.functions.function(field(object, &["filler_gap"])?)?,
                    ];
                    Ok(this.ore_vein(
                        [
                            block_state(object, "ore_block")?,
                            block_state(object, "raw_ore_block")?,
                            block_state(object, "filler_block")?,
                        ],
                        chance,
                        functions,
                    ))
                }
                kind => Err(CompileError::new(format!(
                    "unknown material rule type `{kind}`"
                ))),
            }
        })
    }

    fn ore_vein(
        &mut self,
        [ore_block, raw_ore_block, filler_block]: [&'static BlockState; 3],
        raw_ore_chance: f32,
        functions: VeinFunctions,
    ) -> MaterialRule {
        let slot = self
            .veins
            .iter()
            .position(|vein| *vein == functions)
            .unwrap_or_else(|| {
                self.veins.push(functions);
                self.veins.len() - 1
            });
        MaterialRule::OreVein(OreVeinMaterialRule {
            ore_block,
            raw_ore_block,
            filler_block,
            raw_ore_chance,
            min_y: slot as i32,
            max_y: i32::MAX,
            is_iron: false,
        })
    }

    /// The two veins of pre-26.4 settings, which came before every surface rule.
    pub fn old_ore_veins(&mut self, router: &Map<String, Value>) -> Result<[MaterialRule; 2]> {
        let copper = self.old_ore_vein(router, "toggle", 0, 51)?;
        let iron = self.old_ore_vein(router, "negated", -60, -7)?;
        Ok([
            self.ore_vein(
                [
                    Block::COPPER_ORE.default_state,
                    Block::RAW_COPPER_BLOCK.default_state,
                    Block::GRANITE.default_state,
                ],
                0.02,
                copper,
            ),
            self.ore_vein(
                [
                    Block::DEEPSLATE_IRON_ORE.default_state,
                    Block::RAW_IRON_BLOCK.default_state,
                    Block::TUFF.default_state,
                ],
                0.02,
                iron,
            ),
        ])
    }

    /// Pre-26.4 `OreVeinifier`, written with the functions 26.4 replaced it with.
    fn old_ore_vein(
        &mut self,
        router: &Map<String, Value>,
        sign: &str,
        min_y: i32,
        end_y: i32,
    ) -> Result<VeinFunctions> {
        let toggle = field(router, &["vein_toggle"])?;
        let ridged = field(router, &["vein_ridged"])?;
        let gap = field(router, &["vein_gap"])?;
        let signed = if sign == "negated" {
            json!({"type": "negate", "input": toggle})
        } else {
            toggle.clone()
        };
        let y = json!({
            "type": "y_clamped_gradient",
            "from_y": -4064, "from_value": -4064.0, "to_y": 4062, "to_value": 4062.0
        });
        let choice = |input: Value, min: f64, max: f64, inside: Value| {
            json!({
                "type": "range_choice", "input": input, "min_inclusive": min, "max_exclusive": max,
                "when_in_range": inside, "when_out_of_range": -1.0
            })
        };
        let edge = json!({
            "type": "clamp", "min": 0.0, "max": 20.0,
            "input": {
                "type": "min",
                "left": {"type": "sub", "left": end_y - 1, "right": y},
                "right": {"type": "sub", "left": y, "right": min_y}
            }
        });
        let veininess = json!({
            "type": "add",
            "left": {"type": "sub", "left": signed, "right": 0.4},
            "right": {
                "type": "add", "right": -0.2,
                "left": {"type": "mul", "left": edge, "right": 0.01}
            }
        });
        let density = choice(
            y,
            f64::from(min_y),
            f64::from(end_y),
            choice(
                ridged.clone(),
                -1_000_000.0,
                0.0,
                choice(veininess, 0.0, 1_000_000.0, json!(0.7)),
            ),
        );
        let richness = json!({
            "type": "add", "right": -0.3,
            "left": {
                "type": "clamp", "min": 0.4, "max": 0.6,
                "input": {"type": "abs", "input": toggle}
            }
        });
        let filler_gap = json!({"type": "sub", "left": -0.3, "right": gap});
        Ok([
            self.functions.function(&density)?,
            self.functions.function(&richness)?,
            self.functions.function(&filler_gap)?,
        ])
    }

    fn condition(&mut self, json: &Value) -> Result<MaterialCondition> {
        if let Some(raw_id) = json.as_str() {
            let id = normalize_id(raw_id);
            let snapshot = self.functions.snapshot;
            let Some(json) = snapshot.get_material_condition(&id) else {
                return Err(CompileError::new(format!(
                    "unknown material condition `{id}`"
                )));
            };
            return self.nested(Some(("material condition", &id)), |this| {
                this.condition(json)
            });
        }
        let object = object(json, "material condition")?;
        self.nested(None, |this| {
            Ok(match strip_minecraft(text(object, &["type"])?) {
                "biome" => MaterialCondition::Biome(BiomeMaterialCondition {
                    biome_is: this.biomes(field(object, &["biome_is"])?)?,
                }),
                "noise_threshold" => {
                    let noise = this.functions.noise(text(object, &["noise"])?)?;
                    let mut noise = copy_noise(&this.functions.noises[noise.0]);
                    if object.contains_key("is_3d") && boolean(object, "is_3d")? {
                        noise.id |= NOISE_THRESHOLD_3D;
                    }
                    MaterialCondition::NoiseThreshold(NoiseThresholdMaterialCondition {
                        noise,
                        min_threshold: number(field(object, &["min_threshold"])?, "min_threshold")?,
                        max_threshold: number(field(object, &["max_threshold"])?, "max_threshold")?,
                    })
                }
                "vertical_gradient" => {
                    let name = normalize_id(text(object, &["random_name"])?);
                    let (random_lo, random_hi) = half_hashes(&name);
                    this.gradient_hashes
                        .insert(random_lo, java_string_hash(&name));
                    MaterialCondition::VerticalGradient(VerticalGradientMaterialCondition {
                        random_lo,
                        random_hi,
                        true_at_and_below: this.anchor(object, "true_at_and_below")?,
                        false_at_and_above: this.anchor(object, "false_at_and_above")?,
                    })
                }
                "y_above" => MaterialCondition::YAbove(AboveYMaterialCondition {
                    anchor: this.anchor(object, "anchor")?,
                    surface_depth_multiplier: depth_multiplier(object)?,
                    add_stone_depth: boolean(object, "add_stone_depth")?,
                }),
                "water" => MaterialCondition::Water(WaterMaterialCondition {
                    offset: integer(field(object, &["offset"])?, "offset")?,
                    surface_depth_multiplier: depth_multiplier(object)?,
                    add_stone_depth: boolean(object, "add_stone_depth")?,
                }),
                "temperature" => MaterialCondition::Temperature,
                "steep" => MaterialCondition::Steep,
                "hole" => MaterialCondition::Hole(HoleMaterialCondition),
                "above_preliminary_surface" => {
                    MaterialCondition::AbovePreliminarySurface(SurfaceMaterialCondition)
                }
                "not" => MaterialCondition::Not(NotMaterialCondition {
                    invert: leak(this.condition(field(object, &["invert"])?)?),
                }),
                "stone_depth" => MaterialCondition::StoneDepth(StoneDepthMaterialCondition {
                    offset: integer(field(object, &["offset"])?, "offset")?,
                    add_surface_depth: boolean(object, "add_surface_depth")?,
                    secondary_depth_range: integer(
                        field(object, &["secondary_depth_range"])?,
                        "secondary_depth_range",
                    )?,
                    surface_type: match text(object, &["surface_type"])? {
                        "floor" => VerticalSurfaceType::Floor,
                        "ceiling" => VerticalSurfaceType::Ceiling,
                        kind => {
                            return Err(CompileError::new(format!(
                                "unknown surface type `{kind}`"
                            )));
                        }
                    },
                }),
                kind => {
                    return Err(CompileError::new(format!(
                        "unknown material condition type `{kind}`"
                    )));
                }
            })
        })
    }

    /// Anchors are resolved here because the generated offsets cannot hold every datapack value.
    fn anchor(&self, object: &Map<String, Value>, name: &str) -> Result<YOffset> {
        let y = self.functions.anchors.resolve(field(object, &[name])?)?;
        Ok(YOffset::Absolute(Absolute {
            absolute: y.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16,
        }))
    }

    fn biomes(&self, selector: &Value) -> Result<&'static [&'static Biome]> {
        let entries = match selector {
            Value::Array(entries) => entries.as_slice(),
            entry => std::slice::from_ref(entry),
        };
        let mut biomes: Vec<&'static Biome> = Vec::with_capacity(entries.len());
        for entry in entries {
            let name = entry
                .as_str()
                .ok_or_else(|| CompileError::new(format!("invalid biome selector {entry}")))?;
            if let Some(tag) = name.strip_prefix('#') {
                let members = lodatium_data::tag_runtime::get_tag_values_resolved(
                    RegistryKey::WorldgenBiome,
                    &normalize_id(tag),
                )
                .ok_or_else(|| CompileError::new(format!("unknown biome tag `{name}`")))?;
                biomes.extend(
                    members
                        .iter()
                        .filter_map(|member| resolve_biome_id(member))
                        .map(|id| self.biomes[usize::from(id)]),
                );
            } else {
                let id = resolve_biome_id(name)
                    .ok_or_else(|| CompileError::new(format!("unknown biome `{name}`")))?;
                biomes.push(self.biomes[usize::from(id)]);
            }
        }
        Ok(biomes.leak())
    }
}

fn object<'v>(json: &'v Value, kind: &str) -> Result<&'v Map<String, Value>> {
    json.as_object()
        .ok_or_else(|| CompileError::new(format!("invalid {kind} {json}")))
}

fn block_state(object: &Map<String, Value>, name: &str) -> Result<&'static BlockState> {
    let state = field(object, &[name])?;
    parse_block_state_json(state)
        .ok_or_else(|| CompileError::new(format!("unknown block state {state}")))
}

fn depth_multiplier(object: &Map<String, Value>) -> Result<i32> {
    let name = "surface_depth_multiplier";
    integer_in(field(object, &[name])?, name, -20..=20)
}
