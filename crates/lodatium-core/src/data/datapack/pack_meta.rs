//! Parsing and validation of `pack.mcmeta` for Minecraft Java Edition 26.4.1 (format 129.0).
//!
//! Mirrors vanilla `PackMetadataSection`, `PackFormat`, `OverlayMetadataSection`,
//! `ResourceFilterSection` and `FeatureFlagsMetadataSection`.

use std::fmt;
use std::fs;
use std::io::Read;
use std::path::Path;

use lodatium_util::text::TextComponent;
use lodatium_world::world_info::feature_flags;
use serde_json::{Map, Value};

use super::filter_regex::FilterRegex;
use super::{KnownPackData, strip_json_bom};

/// Bounds reading a `pack.mcmeta`, far above any real one.
pub const MAX_PACK_MCMETA_BYTES: u64 = 1024 * 1024;

/// Last legacy data pack format that did not require `min_format` / `max_format`.
const LAST_PRE_MINOR_DATA_PACK_FORMAT: u32 = 81;

/// Data pack format targeted by this server (`129.0` for Minecraft Java Edition 26.4.1).
#[must_use]
pub const fn current_data_pack_format() -> PackFormatVersion {
    PackFormatVersion {
        major: lodatium_data::game_version::DATA_PACK_FORMAT_MAJOR as u32,
        minor: lodatium_data::game_version::DATA_PACK_FORMAT_MINOR as u32,
    }
}

/// Major/minor pack format version (vanilla `PackFormat`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PackFormatVersion {
    pub major: u32,
    pub minor: u32,
}

impl PackFormatVersion {
    #[must_use]
    pub const fn new(major: u32, minor: u32) -> Self {
        Self { major, minor }
    }

    #[must_use]
    pub const fn min_of_major(major: u32) -> Self {
        Self { major, minor: 0 }
    }

    #[must_use]
    pub const fn max_of_major(major: u32) -> Self {
        Self {
            major,
            minor: u32::MAX,
        }
    }
}

impl fmt::Display for PackFormatVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.minor == 0 || self.minor == u32::MAX {
            write!(f, "{}", self.major)
        } else {
            write!(f, "{}.{}", self.major, self.minor)
        }
    }
}

/// Inclusive range of supported pack formats (`PackFormat.InclusiveRange`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PackFormatRange {
    pub min: PackFormatVersion,
    pub max: PackFormatVersion,
}

impl PackFormatRange {
    #[must_use]
    pub const fn compatibility(self, current: PackFormatVersion) -> PackCompatibility {
        if current.major < self.min.major
            || (current.major == self.min.major && current.minor < self.min.minor)
        {
            PackCompatibility::TooNew
        } else if current.major > self.max.major
            || (current.major == self.max.major && current.minor > self.max.minor)
        {
            PackCompatibility::TooOld
        } else {
            PackCompatibility::Compatible
        }
    }
}

/// Compatibility classification against the server's pack format.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PackCompatibility {
    Compatible,
    TooOld,
    TooNew,
    InvalidFormat,
}

impl PackCompatibility {
    #[must_use]
    pub const fn is_compatible(self) -> bool {
        matches!(self, Self::Compatible)
    }
}

/// An overlay entry from `pack.mcmeta`'s `overlays.entries`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackOverlay {
    pub directory: String,
    pub formats: PackFormatRange,
}

impl PackOverlay {
    #[must_use]
    pub const fn is_applicable(&self, current: PackFormatVersion) -> bool {
        self.formats.compatibility(current).is_compatible()
    }
}

/// A resource filter rule from `pack.mcmeta`'s `filter.block`.
#[derive(Clone, Debug)]
pub struct PackFilterPattern {
    pub namespace: Option<FilterRegex>,
    pub path: Option<FilterRegex>,
}

impl PackFilterPattern {
    #[must_use]
    pub fn matches_namespace(&self, namespace: &str) -> bool {
        self.namespace
            .as_ref()
            .is_none_or(|regex| regex.is_match(namespace))
    }

    #[must_use]
    pub fn matches_path(&self, path: &str) -> bool {
        self.path.as_ref().is_none_or(|regex| regex.is_match(path))
    }

    #[must_use]
    pub fn matches(&self, namespace: &str, path: &str) -> bool {
        self.matches_namespace(namespace) && self.matches_path(path)
    }
}

/// Validated metadata parsed from `pack.mcmeta`.
#[derive(Clone, Debug)]
pub struct PackMetadata {
    pub description: TextComponent,
    pub description_plain: String,
    pub format_range: Option<PackFormatRange>,
    pub pack_format: u32,
    pub compatibility: PackCompatibility,
    pub diagnostics: Vec<String>,
    pub requested_features: Vec<&'static str>,
    pub overlays: Vec<PackOverlay>,
    pub filter: Vec<PackFilterPattern>,
    pub known_packs: Vec<KnownPackData>,
}

impl PackMetadata {
    /// Returns the overlay directory names applicable to `current`, in declaration order.
    #[must_use]
    pub fn applicable_overlays(&self, current: PackFormatVersion) -> Vec<&str> {
        self.overlays
            .iter()
            .filter(|overlay| overlay.is_applicable(current))
            .map(|overlay| overlay.directory.as_str())
            .collect()
    }
}

/// Why `pack.mcmeta` was rejected.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PackMetaError {
    /// No `pack.mcmeta` or no `pack` section in it.
    Missing,
    /// Unreadable or malformed metadata.
    Invalid(String),
    UnknownFeatures(Vec<String>),
}

impl fmt::Display for PackMetaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing => f.write_str("missing pack.mcmeta or pack section"),
            Self::Invalid(reason) => f.write_str(reason),
            Self::UnknownFeatures(unknown) => write!(f, "unknown feature ids {unknown:?}"),
        }
    }
}

impl std::error::Error for PackMetaError {}

/// Validates an overlay directory name matching vanilla `OverlayMetadataSection.DIR_VALIDATOR`.
///
/// Accepts lowercase ASCII letters, digits, `_`, `-`, and non-traversal `.` (for example
/// `experiment.erosion`).
#[must_use]
pub fn is_valid_overlay_directory(dir: &str) -> bool {
    !dir.is_empty()
        && dir != "."
        && dir != ".."
        && !dir.contains("..")
        && !dir.starts_with('.')
        && !dir.ends_with('.')
        && dir.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-' || b == b'.'
        })
}

/// Reads and validates `pack.mcmeta` from `pack_path`.
pub fn parse_pack_mcmeta(pack_path: &Path) -> Result<PackMetadata, PackMetaError> {
    let file = match fs::File::open(pack_path.join("pack.mcmeta")) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(PackMetaError::Missing);
        }
        Err(error) => return Err(PackMetaError::Invalid(error.to_string())),
    };
    let mut content = String::new();
    file.take(MAX_PACK_MCMETA_BYTES + 1)
        .read_to_string(&mut content)
        .map_err(|error| PackMetaError::Invalid(error.to_string()))?;
    if content.len() as u64 > MAX_PACK_MCMETA_BYTES {
        return Err(PackMetaError::Invalid(format!(
            "pack.mcmeta is larger than {MAX_PACK_MCMETA_BYTES} bytes"
        )));
    }
    parse_pack_mcmeta_str(&content)
}

/// Parses and validates `pack.mcmeta` JSON text against the current server data pack format.
pub fn parse_pack_mcmeta_str(raw: &str) -> Result<PackMetadata, PackMetaError> {
    parse_pack_mcmeta_str_for(raw, current_data_pack_format())
}

/// Parses and validates `pack.mcmeta` JSON text against an explicit target `current` format.
pub fn parse_pack_mcmeta_str_for(
    raw: &str,
    current: PackFormatVersion,
) -> Result<PackMetadata, PackMetaError> {
    let mut content = raw.to_owned();
    strip_json_bom(&mut content);
    let meta: Value = serde_json::from_str(&content)
        .map_err(|error| PackMetaError::Invalid(error.to_string()))?;
    let meta = meta
        .as_object()
        .ok_or_else(|| PackMetaError::Invalid("pack.mcmeta is not a JSON object".to_owned()))?;
    let Some(pack_val) = meta.get("pack") else {
        return Err(PackMetaError::Missing);
    };
    let pack = pack_val
        .as_object()
        .ok_or_else(|| PackMetaError::Invalid("pack section is not a JSON object".to_owned()))?;

    let desc_val = pack.get("description").ok_or_else(|| {
        PackMetaError::Invalid("pack.description is missing or not a text component".to_owned())
    })?;
    let description: TextComponent = serde_json::from_value(desc_val.clone()).map_err(|error| {
        PackMetaError::Invalid(format!(
            "pack.description is not a valid text component: {error}"
        ))
    })?;
    let description_plain = desc_val.as_str().map_or_else(
        || description.clone().to_pretty_console(),
        ToOwned::to_owned,
    );

    let mut diagnostics = Vec::new();
    let (format_range, pack_format, compatibility) = match parse_pack_format_range(pack) {
        Ok(range) => {
            let compat = range.compatibility(current);
            match compat {
                PackCompatibility::Compatible | PackCompatibility::InvalidFormat => {}
                PackCompatibility::TooOld => diagnostics.push(format!(
                    "Pack format range {}..={} is older than server format {}",
                    range.min, range.max, current
                )),
                PackCompatibility::TooNew => diagnostics.push(format!(
                    "Pack format range {}..={} is newer than server format {}",
                    range.min, range.max, current
                )),
            }
            let primary_major = pack
                .get("pack_format")
                .and_then(Value::as_u64)
                .map_or(range.max.major, |v| v as u32);
            (Some(range), primary_major, compat)
        }
        Err(reason) => {
            // Vanilla `PackMetadataSection.FALLBACK_CODEC` accepts description-only packs while
            // marking format compatibility invalid.
            diagnostics.push(reason);
            (None, current.major, PackCompatibility::InvalidFormat)
        }
    };

    let requested_features = parse_features_section(meta)?;
    let overlays = parse_overlays_section(meta, &mut diagnostics)?;
    let filter = parse_filter_section(meta)?;
    let known_packs = parse_known_packs(meta, pack);

    Ok(PackMetadata {
        description,
        description_plain,
        format_range,
        pack_format,
        compatibility,
        diagnostics,
        requested_features,
        overlays,
        filter,
        known_packs,
    })
}

/// Extracts overlay directory names from raw `pack.mcmeta` text for safe ZIP staging.
/// Invalid or unsafe directory names are skipped.
#[must_use]
pub fn extract_overlay_dirs_from_mcmeta(raw: &str) -> Vec<String> {
    let mut content = raw.to_owned();
    strip_json_bom(&mut content);
    let Ok(Value::Object(meta)) = serde_json::from_str::<Value>(&content) else {
        return Vec::new();
    };
    let Some(entries) = meta
        .get("overlays")
        .and_then(Value::as_object)
        .and_then(|o| o.get("entries"))
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };
    let mut dirs = Vec::new();
    for entry in entries {
        if let Some(dir) = entry.get("directory").and_then(Value::as_str)
            && is_valid_overlay_directory(dir)
            && !dirs.iter().any(|existing: &String| existing == dir)
        {
            dirs.push(dir.to_owned());
        }
    }
    dirs
}

fn json_to_u32(value: &Value) -> Option<u32> {
    if let Some(u) = value.as_u64() {
        return u32::try_from(u).ok();
    }
    let f = value.as_f64()?;
    (f.is_finite() && f >= 0.0 && f <= f64::from(u32::MAX) && f.fract() == 0.0).then_some(f as u32)
}

fn parse_format_bound(value: &Value, is_max: bool) -> Result<PackFormatVersion, String> {
    match value {
        Value::Number(_) => {
            let major =
                json_to_u32(value).ok_or_else(|| format!("invalid format integer: {value}"))?;
            Ok(if is_max {
                PackFormatVersion::max_of_major(major)
            } else {
                PackFormatVersion::min_of_major(major)
            })
        }
        Value::Array(arr) => {
            if arr.is_empty() || arr.len() > 2 {
                return Err(format!(
                    "format tuple must have 1 or 2 integers, got {}",
                    arr.len()
                ));
            }
            let major =
                json_to_u32(&arr[0]).ok_or_else(|| format!("invalid major version in {value}"))?;
            let minor = if arr.len() == 2 {
                json_to_u32(&arr[1]).ok_or_else(|| format!("invalid minor version in {value}"))?
            } else if is_max {
                u32::MAX
            } else {
                0
            };
            Ok(PackFormatVersion::new(major, minor))
        }
        _ => Err(format!(
            "format version must be an integer or [major, minor] array, got {value}"
        )),
    }
}

fn parse_legacy_formats_range(value: &Value) -> Result<PackFormatRange, String> {
    match value {
        Value::Number(num) => {
            let v = num
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .ok_or_else(|| format!("invalid supported_formats integer: {value}"))?;
            Ok(PackFormatRange {
                min: PackFormatVersion::min_of_major(v),
                max: PackFormatVersion::max_of_major(v),
            })
        }
        Value::Array(arr) => {
            if arr.len() != 2 {
                return Err(format!(
                    "supported_formats list must have 2 elements, got {}",
                    arr.len()
                ));
            }
            let min = arr[0]
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .ok_or_else(|| format!("invalid min format in {value}"))?;
            let max = arr[1]
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .ok_or_else(|| format!("invalid max format in {value}"))?;
            if min > max {
                return Err(format!("format min {min} > max {max}"));
            }
            Ok(PackFormatRange {
                min: PackFormatVersion::min_of_major(min),
                max: PackFormatVersion::max_of_major(max),
            })
        }
        Value::Object(obj) => {
            let min = obj
                .get("min_inclusive")
                .and_then(Value::as_u64)
                .and_then(|n| u32::try_from(n).ok())
                .ok_or_else(|| "missing or invalid min_inclusive".to_owned())?;
            let max = obj
                .get("max_inclusive")
                .and_then(Value::as_u64)
                .and_then(|n| u32::try_from(n).ok())
                .ok_or_else(|| "missing or invalid max_inclusive".to_owned())?;
            if min > max {
                return Err(format!("min_inclusive {min} > max_inclusive {max}"));
            }
            Ok(PackFormatRange {
                min: PackFormatVersion::min_of_major(min),
                max: PackFormatVersion::max_of_major(max),
            })
        }
        _ => Err(format!("invalid supported_formats value: {value}")),
    }
}

/// Parses `min_format` / `max_format` (26.4+) or legacy `pack_format` / `supported_formats`.
fn parse_pack_format_range(pack: &Map<String, Value>) -> Result<PackFormatRange, String> {
    let has_min = pack.contains_key("min_format");
    let has_max = pack.contains_key("max_format");

    if has_min || has_max {
        let min_val = pack
            .get("min_format")
            .ok_or_else(|| "max_format specified without min_format".to_owned())?;
        let max_val = pack
            .get("max_format")
            .ok_or_else(|| "min_format specified without max_format".to_owned())?;
        let min = parse_format_bound(min_val, false)?;
        let max = parse_format_bound(max_val, true)?;
        if min > max {
            return Err(format!("min_format {min} is greater than max_format {max}"));
        }
        // Validate optional legacy fields if present alongside new fields.
        if let Some(legacy_pf) = pack.get("pack_format") {
            let pf = json_to_u32(legacy_pf)
                .ok_or_else(|| format!("invalid pack_format: {legacy_pf}"))?;
            if let Some(sf) = pack.get("supported_formats") {
                let legacy_range = parse_legacy_formats_range(sf)?;
                if pf < legacy_range.min.major || pf > legacy_range.max.major {
                    return Err(format!(
                        "pack_format {pf} is outside supported_formats {}..={}",
                        legacy_range.min.major, legacy_range.max.major
                    ));
                }
            }
        }
        return Ok(PackFormatRange { min, max });
    }

    if let Some(pf_val) = pack.get("pack_format") {
        let pf = pf_val
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .ok_or_else(|| format!("invalid pack_format: {pf_val}"))?;
        let range = if let Some(sf) = pack.get("supported_formats") {
            let r = parse_legacy_formats_range(sf)?;
            if pf < r.min.major || pf > r.max.major {
                return Err(format!(
                    "pack_format {pf} is outside supported_formats {}..={}",
                    r.min.major, r.max.major
                ));
            }
            r
        } else {
            PackFormatRange {
                min: PackFormatVersion::min_of_major(pf),
                max: PackFormatVersion::max_of_major(pf),
            }
        };
        if range.max.major > LAST_PRE_MINOR_DATA_PACK_FORMAT {
            // Legacy pack_format > 81 without min_format/max_format is deprecated in 1.21.9+/26.x,
            // but we still compute its range cleanly.
        }
        return Ok(range);
    }

    Err("pack.mcmeta is missing min_format/max_format or pack_format".to_owned())
}

fn parse_features_section(meta: &Map<String, Value>) -> Result<Vec<&'static str>, PackMetaError> {
    let Some(section) = meta.get("features") else {
        return Ok(Vec::new());
    };
    let requested = section
        .get("enabled")
        .and_then(Value::as_array)
        .ok_or_else(|| PackMetaError::Invalid("features.enabled is not a list".to_owned()))?;
    let mut features = Vec::new();
    let mut unknown = Vec::new();
    for id in requested {
        let id = id
            .as_str()
            .ok_or_else(|| PackMetaError::Invalid("feature id is not a string".to_owned()))?;
        let full = if id.contains(':') {
            id.to_owned()
        } else {
            format!("minecraft:{id}")
        };
        match feature_flags::ALL.iter().find(|flag| **flag == full) {
            Some(flag) => features.push(*flag),
            None => unknown.push(id.to_owned()),
        }
    }
    if unknown.is_empty() {
        Ok(features)
    } else {
        Err(PackMetaError::UnknownFeatures(unknown))
    }
}

fn parse_overlays_section(
    meta: &Map<String, Value>,
    diagnostics: &mut Vec<String>,
) -> Result<Vec<PackOverlay>, PackMetaError> {
    let Some(overlays_val) = meta.get("overlays") else {
        return Ok(Vec::new());
    };
    let overlays_obj = overlays_val.as_object().ok_or_else(|| {
        PackMetaError::Invalid("overlays section is not a JSON object".to_owned())
    })?;
    let entries = overlays_obj
        .get("entries")
        .and_then(Value::as_array)
        .ok_or_else(|| PackMetaError::Invalid("overlays.entries is not a list".to_owned()))?;
    let mut result = Vec::with_capacity(entries.len());
    for (index, entry_val) in entries.iter().enumerate() {
        let entry = entry_val.as_object().ok_or_else(|| {
            PackMetaError::Invalid(format!("overlays.entries[{index}] is not a JSON object"))
        })?;
        let directory = entry
            .get("directory")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                PackMetaError::Invalid(format!("overlays.entries[{index}].directory is missing"))
            })?;
        if !is_valid_overlay_directory(directory) {
            return Err(PackMetaError::Invalid(format!(
                "overlays.entries[{index}].directory '{directory}' is not a valid directory name"
            )));
        }
        let formats = if entry.contains_key("min_format") || entry.contains_key("max_format") {
            let min_val = entry.get("min_format").ok_or_else(|| {
                PackMetaError::Invalid(format!(
                    "overlays.entries[{index}] has max_format without min_format"
                ))
            })?;
            let max_val = entry.get("max_format").ok_or_else(|| {
                PackMetaError::Invalid(format!(
                    "overlays.entries[{index}] has min_format without max_format"
                ))
            })?;
            let min = parse_format_bound(min_val, false).map_err(PackMetaError::Invalid)?;
            let max = parse_format_bound(max_val, true).map_err(PackMetaError::Invalid)?;
            if min > max {
                return Err(PackMetaError::Invalid(format!(
                    "overlays.entries[{index}] min_format {min} > max_format {max}"
                )));
            }
            PackFormatRange { min, max }
        } else if let Some(formats_val) = entry.get("formats") {
            parse_legacy_formats_range(formats_val).map_err(PackMetaError::Invalid)?
        } else {
            diagnostics.push(format!(
                "overlays.entries[{index}] ('{directory}') is missing min_format/max_format or formats"
            ));
            continue;
        };
        result.push(PackOverlay {
            directory: directory.to_owned(),
            formats,
        });
    }
    Ok(result)
}

fn parse_filter_section(
    meta: &Map<String, Value>,
) -> Result<Vec<PackFilterPattern>, PackMetaError> {
    let Some(filter_val) = meta.get("filter") else {
        return Ok(Vec::new());
    };
    let filter_obj = filter_val
        .as_object()
        .ok_or_else(|| PackMetaError::Invalid("filter section is not a JSON object".to_owned()))?;
    let block = filter_obj
        .get("block")
        .and_then(Value::as_array)
        .ok_or_else(|| PackMetaError::Invalid("filter.block is not a list".to_owned()))?;
    let mut patterns = Vec::with_capacity(block.len());
    for (index, item) in block.iter().enumerate() {
        let obj = item.as_object().ok_or_else(|| {
            PackMetaError::Invalid(format!("filter.block[{index}] is not a JSON object"))
        })?;
        let namespace = match obj.get("namespace") {
            None => None,
            Some(v) => {
                let s = v.as_str().ok_or_else(|| {
                    PackMetaError::Invalid(format!(
                        "filter.block[{index}].namespace is not a string"
                    ))
                })?;
                Some(FilterRegex::compile(s).map_err(|err| {
                    PackMetaError::Invalid(format!(
                        "filter.block[{index}].namespace regex error: {err}"
                    ))
                })?)
            }
        };
        let path = match obj.get("path") {
            None => None,
            Some(v) => {
                let s = v.as_str().ok_or_else(|| {
                    PackMetaError::Invalid(format!("filter.block[{index}].path is not a string"))
                })?;
                Some(FilterRegex::compile(s).map_err(|err| {
                    PackMetaError::Invalid(format!("filter.block[{index}].path regex error: {err}"))
                })?)
            }
        };
        patterns.push(PackFilterPattern { namespace, path });
    }
    Ok(patterns)
}

fn parse_known_packs(meta: &Map<String, Value>, pack: &Map<String, Value>) -> Vec<KnownPackData> {
    let mut known_packs = Vec::new();
    let parse_item = |item: &Value| -> Option<KnownPackData> {
        let ns = item.get("namespace").and_then(Value::as_str)?;
        let id = item.get("id").and_then(Value::as_str)?;
        let ver = item.get("version").and_then(Value::as_str)?;
        Some(KnownPackData {
            namespace: ns.to_owned(),
            id: id.to_owned(),
            version: ver.to_owned(),
        })
    };

    if let Some(packs_array) = meta.get("known_packs").and_then(Value::as_array) {
        for item in packs_array {
            if let Some(kp) = parse_item(item) {
                known_packs.push(kp);
            }
        }
    } else if let Some(item) = meta.get("known_pack") {
        if let Some(kp) = parse_item(item) {
            known_packs.push(kp);
        }
    } else if let Some(packs_array) = pack.get("known_packs").and_then(Value::as_array) {
        for item in packs_array {
            if let Some(kp) = parse_item(item) {
                known_packs.push(kp);
            }
        }
    } else if let Some(item) = pack.get("known_pack")
        && let Some(kp) = parse_item(item)
    {
        known_packs.push(kp);
    }

    known_packs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_26_4_min_and_max_format_integers_and_tuples() {
        let meta = parse_pack_mcmeta_str_for(
            r#"{"pack":{"description":"26.4 pack","min_format":129,"max_format":129}}"#,
            PackFormatVersion::new(129, 0),
        )
        .expect("valid 26.4 pack");
        assert_eq!(meta.compatibility, PackCompatibility::Compatible);
        assert_eq!(meta.pack_format, 129);
        assert!(meta.diagnostics.is_empty());

        let tuple_meta = parse_pack_mcmeta_str_for(
            r#"{"pack":{"description":{"translate":"pack.test"},"min_format":[129,0],"max_format":[129,1]}}"#,
            PackFormatVersion::new(129, 0),
        )
        .expect("valid tuple pack");
        assert_eq!(tuple_meta.compatibility, PackCompatibility::Compatible);
        assert_eq!(
            tuple_meta.format_range,
            Some(PackFormatRange {
                min: PackFormatVersion::new(129, 0),
                max: PackFormatVersion::new(129, 1),
            })
        );

        // `max_format: 107` expands to (107, u32::MAX), so min [107, 1] <= max 107 is valid.
        let unit_test_style = parse_pack_mcmeta_str_for(
            r#"{"pack":{"description":"Real Lodatium GameTests","min_format":[107,1],"max_format":107}}"#,
            PackFormatVersion::new(129, 0),
        )
        .expect("valid older pack");
        assert_eq!(unit_test_style.compatibility, PackCompatibility::TooOld);
        assert!(!unit_test_style.diagnostics.is_empty());

        let too_new = parse_pack_mcmeta_str_for(
            r#"{"pack":{"description":"Future","min_format":[129,1],"max_format":130}}"#,
            PackFormatVersion::new(129, 0),
        )
        .expect("valid future pack");
        assert_eq!(too_new.compatibility, PackCompatibility::TooNew);
    }

    #[test]
    fn validates_text_component_description_and_fallback_format() {
        let rich = parse_pack_mcmeta_str(
            r#"{"pack":{"description":[{"text":"Hello ","color":"gold"},{"text":"World"}],"min_format":129,"max_format":129}}"#,
        )
        .expect("rich component");
        assert_eq!(rich.compatibility, PackCompatibility::Compatible);

        // Invalid text component (empty array, invalid object with no content) rejected.
        assert!(parse_pack_mcmeta_str(r#"{"pack":{"description":[]}}"#).is_err());
        assert!(parse_pack_mcmeta_str(r#"{"pack":{"description":123}}"#).is_err());

        // Bad format falls back to description-only with InvalidFormat diagnostic.
        let bad_fmt = parse_pack_mcmeta_str(r#"{"pack":{"description":"x","min_format":"bad"}}"#)
            .expect("fallback codec");
        assert_eq!(bad_fmt.compatibility, PackCompatibility::InvalidFormat);
        assert!(!bad_fmt.diagnostics.is_empty());
    }

    #[test]
    fn parses_overlays_and_filters() {
        let meta = parse_pack_mcmeta_str_for(
            r#"{
                "pack": {"description": "Overlay & Filter", "min_format": 129, "max_format": 129},
                "overlays": {
                    "entries": [
                        {"directory": "old_overlay", "formats": [48, 81]},
                        {"directory": "v26_4", "min_format": [129, 0], "max_format": 129}
                    ]
                },
                "filter": {
                    "block": [
                        {"namespace": "minecraft", "path": "^recipe/chest\\.json$"}
                    ]
                }
            }"#,
            PackFormatVersion::new(129, 0),
        )
        .expect("overlays & filter");
        assert_eq!(
            meta.applicable_overlays(PackFormatVersion::new(129, 0)),
            vec!["v26_4"]
        );
        assert_eq!(meta.filter.len(), 1);
        assert!(meta.filter[0].matches("minecraft", "recipe/chest.json"));
        assert!(!meta.filter[0].matches("minecraft", "recipe/stick.json"));
        assert!(!meta.filter[0].matches("custom", "recipe/chest.json"));

        // Invalid overlay directory path traversal rejected.
        assert!(
            parse_pack_mcmeta_str(
                r#"{"pack":{"description":"x","min_format":129,"max_format":129},"overlays":{"entries":[{"directory":"../escape","min_format":129,"max_format":129}]}}"#
            )
            .is_err()
        );
        // Invalid filter regex rejected.
        assert!(
            parse_pack_mcmeta_str(
                r#"{"pack":{"description":"x","min_format":129,"max_format":129},"filter":{"block":[{"path":"[unclosed"}]}}"#
            )
            .is_err()
        );
    }
}
