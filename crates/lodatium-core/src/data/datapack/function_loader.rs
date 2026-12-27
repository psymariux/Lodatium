use std::collections::HashMap;
use std::fs;
use std::path::Path;

use lodatium_nbt::compound::NbtCompound;
use lodatium_nbt::tag::NbtTag;
use tracing::warn;

pub fn load_test_functions<S: std::hash::BuildHasher>(
    functions: &mut HashMap<String, Vec<String>, S>,
) -> usize {
    let before = functions.len();
    for &id in lodatium_data::test_function::all_test_function_names() {
        if let Some(content) = lodatium_data::test_function::get_test_function_source(id) {
            match parse_function_content(content) {
                Ok(commands) => {
                    functions.insert(id.to_owned(), commands);
                }
                Err(err) => {
                    warn!("Skipping embedded test function {id}: {err}");
                }
            }
        }
    }
    functions.len() - before
}

pub const MAX_COMMAND_LENGTH: usize = 2_000_000;

/// Returns `true` if a logical function body contains any `$` macro command lines.
#[must_use]
pub fn is_macro_function(lines: &[String]) -> bool {
    lines.iter().any(|line| line.starts_with('$'))
}

/// Validates a macro line (which must start with `$`) and returns the ordered list of
/// `$(var)` variable names referenced on that line.
///
/// Mirrors vanilla `StringTemplate.fromString` + `CommandFunction.fromLines`:
/// - `$/...` is rejected (no leading slash after `$`)
/// - variable names must be non-empty ASCII `[A-Za-z0-9_]+`
/// - unclosed `$(` or empty `$()` are rejected
/// - a macro line must contain at least one `$(var)` placeholder
pub fn parse_macro_placeholders(line: &str) -> Result<Vec<String>, String> {
    let body = line
        .strip_prefix('$')
        .ok_or_else(|| "Macro line must start with '$'".to_owned())?;
    if body.starts_with('/') {
        return Err("Unknown or invalid command after '$' (leading '/' not allowed)".to_owned());
    }

    let bytes = body.as_bytes();
    let mut vars = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'$' && i + 1 < bytes.len() && bytes[i + 1] == b'(' {
            let start = i + 2;
            let mut end = start;
            while end < bytes.len() && bytes[end] != b')' {
                end += 1;
            }
            if end >= bytes.len() {
                return Err("Unterminated macro variable placeholder '$('".to_owned());
            }
            let var_name = &body[start..end];
            if var_name.is_empty() {
                return Err("Empty macro variable placeholder '$()'".to_owned());
            }
            if !var_name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
            {
                return Err(format!("Invalid macro variable name '{var_name}'"));
            }
            vars.push(var_name.to_owned());
            i = end + 1;
        } else {
            i += 1;
        }
    }

    if vars.is_empty() {
        return Err("Macro line contains no $(variable) placeholders".to_owned());
    }
    Ok(vars)
}

/// Formats an [`NbtTag`] using vanilla `MacroFunction.stringify` semantics:
/// - Strings are unquoted raw text
/// - Numeric primitives omit type suffixes (`b`, `s`, `L`, `f`, `d`)
/// - Compounds, lists, and typed arrays serialize as valid SNBT
#[must_use]
pub fn stringify_macro_nbt(tag: &NbtTag) -> String {
    match tag {
        NbtTag::End => String::new(),
        NbtTag::Byte(v) => v.to_string(),
        NbtTag::Short(v) => v.to_string(),
        NbtTag::Int(v) => v.to_string(),
        NbtTag::Long(v) => v.to_string(),
        NbtTag::Float(v) => format_macro_float(f64::from(*v)),
        NbtTag::Double(v) => format_macro_float(*v),
        NbtTag::String(s) => s.to_string(),
        other => format_snbt_tag(other),
    }
}

fn format_macro_float(v: f64) -> String {
    if !v.is_finite() {
        return "0".to_owned();
    }
    if v == 0.0 {
        return "0".to_owned();
    }
    // Vanilla's DecimalFormat("0.###############") avoids scientific notation and trims trailing zeros.
    let s = format!("{v:.15}");
    let trimmed = s.trim_end_matches('0').trim_end_matches('.');
    if trimmed == "-0" || trimmed.is_empty() {
        "0".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn format_snbt_tag(tag: &NbtTag) -> String {
    match tag {
        NbtTag::End => String::new(),
        NbtTag::Byte(v) => format!("{v}b"),
        NbtTag::Short(v) => format!("{v}s"),
        NbtTag::Int(v) => v.to_string(),
        NbtTag::Long(v) => format!("{v}L"),
        NbtTag::Float(v) => format!("{v}f"),
        NbtTag::Double(v) => format!("{v}d"),
        NbtTag::ByteArray(arr) => {
            let items: Vec<String> = arr.iter().map(|b| format!("{b}b")).collect();
            format!("[B;{}]", items.join(","))
        }
        NbtTag::IntArray(arr) => {
            let items: Vec<String> = arr.iter().map(ToString::to_string).collect();
            format!("[I;{}]", items.join(","))
        }
        NbtTag::LongArray(arr) => {
            let items: Vec<String> = arr.iter().map(|l| format!("{l}L")).collect();
            format!("[L;{}]", items.join(","))
        }
        NbtTag::String(s) => quote_snbt_string(s),
        NbtTag::List(list) => {
            let items: Vec<String> = list.iter().map(format_snbt_tag).collect();
            format!("[{}]", items.join(","))
        }
        NbtTag::Compound(comp) => {
            let mut entries = Vec::with_capacity(comp.child_tags.len());
            for (k, v) in &comp.child_tags {
                let key = if is_simple_snbt_key(k) {
                    k.to_string()
                } else {
                    quote_snbt_string(k)
                };
                entries.push(format!("{key}:{}", format_snbt_tag(v)));
            }
            format!("{{{}}}", entries.join(","))
        }
    }
}

fn is_simple_snbt_key(k: &str) -> bool {
    !k.is_empty()
        && k.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'+'))
}

fn quote_snbt_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Expands a `$` macro line using `args`, validating every variable exists and the expanded
/// command contains no newlines and stays within [`MAX_COMMAND_LENGTH`] UTF-16 code units.
pub fn expand_macro_line(line: &str, args: &NbtCompound) -> Result<String, String> {
    let body = line
        .strip_prefix('$')
        .ok_or_else(|| "Macro line must start with '$'".to_owned())?;
    let bytes = body.as_bytes();
    let mut expanded = String::with_capacity(body.len());
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i] == b'$' && i + 1 < bytes.len() && bytes[i + 1] == b'(' {
            let start = i + 2;
            let mut end = start;
            while end < bytes.len() && bytes[end] != b')' {
                end += 1;
            }
            if end >= bytes.len() {
                return Err("Unterminated macro variable placeholder '$('".to_owned());
            }
            let var_name = &body[start..end];
            let value = args
                .get(var_name)
                .ok_or_else(|| format!("Missing macro argument '{var_name}'"))?;
            let rendered = stringify_macro_nbt(value);
            if rendered.contains('\n') || rendered.contains('\r') {
                return Err(format!(
                    "Macro argument '{var_name}' contains forbidden newline characters"
                ));
            }
            expanded.push_str(&rendered);
            i = end + 1;
        } else {
            let ch = body[i..].chars().next().unwrap_or('\0');
            expanded.push(ch);
            i += ch.len_utf8();
        }
    }

    let trimmed = expanded.trim_matches(|c: char| c <= '\u{20}');
    let final_cmd = trimmed.strip_prefix('/').unwrap_or(trimmed);
    if final_cmd.encode_utf16().count() > MAX_COMMAND_LENGTH {
        return Err(format!(
            "Expanded macro command exceeds {MAX_COMMAND_LENGTH} UTF-16 code units"
        ));
    }
    Ok(final_cmd.to_owned())
}

pub fn parse_function_content(content: &str) -> Result<Vec<String>, String> {
    let mut commands = Vec::new();
    let mut pending = String::new();
    let mut pending_utf16_len: usize = 0;
    let mut joining = false;
    for raw in content.lines() {
        // Java's String.trim() removes only chars <= U+0020, unlike Rust's Unicode trim().
        let line = raw.trim_matches(|c: char| c <= '\u{20}');
        // Strip a leading slash only from the first physical line of a logical command.
        let chunk = if joining {
            line
        } else {
            line.strip_prefix('/').unwrap_or(line)
        };
        pending.push_str(chunk);
        pending_utf16_len += chunk.encode_utf16().count();
        // Vanilla checks the accumulated length after each append. For a continuation on the
        // first physical line, vanilla checks only after removing that trailing backslash and
        // appending the next trimmed line, so a 2,000,000-unit line followed by `\` and an empty
        // line is accepted. Defer only that initial case.
        if pending_utf16_len > MAX_COMMAND_LENGTH && (joining || !pending.ends_with('\\')) {
            return Err(format!(
                "Command too long: {pending_utf16_len} > {MAX_COMMAND_LENGTH}"
            ));
        }
        // Vanilla tests the whole accumulated line, not just the current physical line.
        if pending.ends_with('\\') {
            pending.pop();
            pending_utf16_len -= 1;
            joining = true;
        } else {
            let command = std::mem::take(&mut pending);
            pending_utf16_len = 0;
            joining = false;
            // Join continuation lines before deciding whether the logical line is a comment.
            // Vanilla does this after joining, so `# ... \\` followed by `say hi` becomes a
            // single commented-out logical line, while `say hi \\` followed by `#foo` stays a
            // command. Skipping comments earlier would split these cases incorrectly.
            if command.is_empty() || command.starts_with('#') {
                continue;
            }
            if command.starts_with('$') {
                parse_macro_placeholders(&command)?;
            }
            commands.push(command);
        }
    }
    if joining {
        return Err("Line continuation at end of file".to_string());
    }
    Ok(commands)
}

pub fn load_functions_from_dir<S: std::hash::BuildHasher>(
    namespace: &str,
    function_dir: &Path,
    functions: &mut HashMap<String, Vec<String>, S>,
) -> usize {
    if !function_dir.is_dir() {
        return 0;
    }
    load_functions_recursive(namespace, function_dir, function_dir, functions)
}

fn load_functions_recursive<S: std::hash::BuildHasher>(
    namespace: &str,
    base_dir: &Path,
    current_dir: &Path,
    functions: &mut HashMap<String, Vec<String>, S>,
) -> usize {
    let Ok(entries) = fs::read_dir(current_dir) else {
        return 0;
    };
    let mut loaded = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            loaded += load_functions_recursive(namespace, base_dir, &path, functions);
        } else if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("mcfunction"))
            && let Ok(rel_path) = path.strip_prefix(base_dir)
        {
            let mut stem_path = rel_path.to_string_lossy().to_string();
            if let Some(s) = stem_path.strip_suffix(".mcfunction") {
                stem_path = s.to_string();
            }
            // Convert Windows backslashes to forward slashes if any
            let stem_path = stem_path.replace('\\', "/");
            let function_id = format!("{namespace}:{stem_path}");
            if let Ok(content) = fs::read_to_string(&path) {
                match parse_function_content(&content) {
                    Ok(commands) => {
                        functions.insert(function_id, commands);
                        loaded += 1;
                    }
                    Err(err) => {
                        // Vanilla resolves the highest-priority resource before parsing, so a
                        // malformed override must not leave the lower-priority function usable.
                        functions.remove(&function_id);
                        warn!(
                            "Skipping function {function_id} ({}): {err}",
                            path.display()
                        );
                    }
                }
            }
        }
    }
    loaded
}

pub fn load_function_tags_from_dir<S: std::hash::BuildHasher>(
    namespace: &str,
    tags_dir: &Path,
    function_tags: &mut HashMap<String, Vec<String>, S>,
) {
    let function_tags_dir = tags_dir.join("function");
    let function_tags_dir_plural = tags_dir.join("functions");
    for dir in [&function_tags_dir, &function_tags_dir_plural] {
        if dir.is_dir() {
            load_tags_recursive(namespace, dir, dir, function_tags);
        }
    }
}

fn load_tags_recursive<S: std::hash::BuildHasher>(
    namespace: &str,
    base_dir: &Path,
    current_dir: &Path,
    tags: &mut HashMap<String, Vec<String>, S>,
) {
    let Ok(entries) = fs::read_dir(current_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            load_tags_recursive(namespace, base_dir, &path, tags);
        } else if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
            && let Ok(rel_path) = path.strip_prefix(base_dir)
        {
            let mut stem_path = rel_path.to_string_lossy().to_string();
            if let Some(s) = stem_path.strip_suffix(".json") {
                stem_path = s.to_string();
            }
            let stem_path = stem_path.replace('\\', "/");
            let tag_id = format!("{namespace}:{stem_path}");
            if let Ok(content) = super::read_json_file(&path)
                && let Ok(val) = serde_json::from_str::<serde_json::Value>(&content)
                && let Some(values_arr) = val.get("values").and_then(serde_json::Value::as_array)
            {
                let list: Vec<String> = values_arr
                    .iter()
                    .filter_map(|v| v.as_str().map(ToString::to_string))
                    .collect();
                tags.entry(tag_id).or_default().extend(list);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use lodatium_nbt::compound::NbtCompound;
    use lodatium_nbt::tag::NbtTag;

    #[test]
    fn parse_mcfunction_content() {
        let content = "# This is a comment\nsay Hello world\n/give @p diamond 1\n\n# Another comment\ngive @p stick 5\n";
        let lines = super::parse_function_content(content).unwrap();

        assert_eq!(
            lines,
            vec![
                "say Hello world".to_string(),
                "give @p diamond 1".to_string(),
                "give @p stick 5".to_string()
            ]
        );
    }

    #[test]
    fn parse_mcfunction_line_continuation() {
        let content = "say one \\\n  two\nsay three\n";
        let lines = super::parse_function_content(content).unwrap();

        assert_eq!(
            lines,
            vec!["say one two".to_string(), "say three".to_string()]
        );
    }

    #[test]
    fn parse_mcfunction_line_continuation_at_eof_errors() {
        let content = "say before\nsay unfinished\\\n";
        let err = super::parse_function_content(content).unwrap_err();
        assert_eq!(err, "Line continuation at end of file");
    }

    #[test]
    fn parse_mcfunction_line_continuation_at_eof_without_newline_errors() {
        let content = "say unfinished\\";
        let err = super::parse_function_content(content).unwrap_err();
        assert_eq!(err, "Line continuation at end of file");
    }

    #[test]
    fn parse_mcfunction_comment_continuation_hides_joined_line() {
        let content = "# This is a comment \\\nsay hidden\nsay after\n";
        let lines = super::parse_function_content(content).unwrap();
        assert_eq!(lines, vec!["say after".to_string()]);
    }

    #[test]
    fn parse_mcfunction_continuation_into_comment_text() {
        let content = "say Hello \\\n#everyone\n";
        let lines = super::parse_function_content(content).unwrap();
        assert_eq!(lines, vec!["say Hello #everyone".to_string()]);
    }

    #[test]
    fn parse_mcfunction_command_length_limit_utf16() {
        let max = "a".repeat(super::MAX_COMMAND_LENGTH);
        let lines = super::parse_function_content(&max).unwrap();
        assert_eq!(lines.len(), 1);
        let over = "a".repeat(super::MAX_COMMAND_LENGTH + 1);
        assert!(super::parse_function_content(&over).is_err());
    }

    #[test]
    fn parse_and_expand_macro_lines() {
        let lines = super::parse_function_content(
            "$scoreboard players set $(target) $(obj) $(val)\nsay done\n",
        )
        .unwrap();
        assert!(super::is_macro_function(&lines));

        let mut args = NbtCompound::new();
        args.put_string("target", "Alex".to_owned());
        args.put_string("obj", "score".to_owned());
        args.put_int("val", 42);
        assert_eq!(
            super::expand_macro_line(&lines[0], &args).unwrap(),
            "scoreboard players set Alex score 42"
        );

        // Missing variable must error.
        let empty = NbtCompound::new();
        assert!(super::expand_macro_line(&lines[0], &empty).is_err());

        // Malformed macro lines must fail parse.
        assert!(super::parse_function_content("$say no_vars_here").is_err());
        assert!(super::parse_function_content("$say $()").is_err());
        assert!(super::parse_function_content("$say $(unclosed").is_err());
        assert!(super::parse_function_content("$say $(bad-name)").is_err());
        assert!(super::parse_function_content("$/say $(ok)").is_err());

        // Numeric and compound formatting matches vanilla stringify.
        let mut num_args = NbtCompound::new();
        num_args.put_byte("b", 1);
        num_args.put_double("d", 1.5);
        let mut inner = NbtCompound::new();
        inner.put_int("k", 7);
        num_args.put("c", NbtTag::Compound(inner));
        assert_eq!(
            super::expand_macro_line("$say $(b) $(d) $(c)", &num_args).unwrap(),
            "say 1 1.5 {k:7}"
        );
    }
}
