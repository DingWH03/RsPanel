//! Shared declarative Compose stack contract: manifest variable validation,
//! restricted template rendering and Compose security validation.
//!
//! This crate contains no host I/O and is shared by the non-privileged server
//! (pre-validation, rendering) and the privileged agent (`rspanel-container`).
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum StackError {
    #[error("validation failed: {0}")]
    Validation(String),
    #[error("compose validation failed: {0}")]
    Compose(String),
}
pub type Result<T> = std::result::Result<T, StackError>;

fn invalid(msg: impl Into<String>) -> StackError {
    StackError::Validation(msg.into())
}
fn compose_err(msg: impl Into<String>) -> StackError {
    StackError::Compose(msg.into())
}

pub fn sha256_prefixed(data: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(data);
    format!("sha256:{}", hex::encode(h.finalize()))
}

pub fn valid_stack_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

pub fn valid_app_id(id: &str) -> bool {
    let mut chars = id.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_lowercase() || c.is_ascii_digit())
        && id.len() >= 2
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
}

pub fn valid_var_key(key: &str) -> bool {
    let mut chars = key.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_lowercase())
        && key.len() >= 2
        && key.len() <= 41
        && key
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

fn valid_service_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VarType {
    String,
    Number,
    Boolean,
    Port,
    Select,
    Secret,
}
impl VarType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::String => "string",
            Self::Number => "number",
            Self::Boolean => "boolean",
            Self::Port => "port",
            Self::Select => "select",
            Self::Secret => "secret",
        }
    }
    fn parse(s: &str) -> Result<Self> {
        match s {
            "string" => Ok(Self::String),
            "number" => Ok(Self::Number),
            "boolean" => Ok(Self::Boolean),
            "port" => Ok(Self::Port),
            "select" => Ok(Self::Select),
            "secret" => Ok(Self::Secret),
            other => Err(invalid(format!("invalid variable type {other:?}"))),
        }
    }
}

#[derive(Debug, Clone)]
pub struct VariableDef {
    pub key: String,
    pub label: String,
    pub kind: VarType,
    pub required: bool,
    pub default: Option<Value>,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub min_length: Option<usize>,
    pub max_length: Option<usize>,
    pub pattern: Option<String>,
    pub options: Vec<String>,
    pub generate: bool,
}

pub fn parse_variables(manifest: &Value) -> Result<Vec<VariableDef>> {
    let arr = manifest
        .get("variables")
        .and_then(Value::as_array)
        .ok_or_else(|| invalid("manifest variables must be an array"))?;
    if arr.len() > 64 {
        return Err(invalid("manifest variables exceed max 64"));
    }
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(arr.len());
    for v in arr {
        let obj = v
            .as_object()
            .ok_or_else(|| invalid("variable definition must be an object"))?;
        let key = obj
            .get("key")
            .and_then(Value::as_str)
            .ok_or_else(|| invalid("variable key is required"))?;
        if !valid_var_key(key) {
            return Err(invalid(format!("invalid variable key {key:?}")));
        }
        if !seen.insert(key.to_string()) {
            return Err(invalid(format!("duplicate variable key {key}")));
        }
        let label = obj
            .get("label")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty() && s.len() <= 96)
            .ok_or_else(|| invalid(format!("variable {key}: label is required")))?;
        let kind_s = obj
            .get("type")
            .and_then(Value::as_str)
            .ok_or_else(|| invalid(format!("variable {key}: type is required")))?;
        let kind = VarType::parse(kind_s)?;
        let required = match obj.get("required") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(b)) => *b,
            Some(_) => return Err(invalid(format!("variable {key}: required must be boolean"))),
        };
        let default = match obj.get("default") {
            None | Some(Value::Null) => None,
            Some(v) => {
                if kind == VarType::Secret {
                    return Err(invalid(format!(
                        "variable {key}: secret variables must not declare a default"
                    )));
                }
                Some(v.clone())
            }
        };
        let num_field = |name: &str| -> Result<Option<f64>> {
            match obj.get(name) {
                None | Some(Value::Null) => Ok(None),
                Some(v) => v
                    .as_f64()
                    .map(Some)
                    .ok_or_else(|| invalid(format!("variable {key}: {name} must be numeric"))),
            }
        };
        let int_field = |name: &str| -> Result<Option<usize>> {
            match obj.get(name) {
                None | Some(Value::Null) => Ok(None),
                Some(v) => v
                    .as_u64()
                    .map(|n| Some(n as usize))
                    .ok_or_else(|| invalid(format!("variable {key}: {name} must be an integer"))),
            }
        };
        let min_length = int_field("min_length")?;
        let max_length = int_field("max_length")?;
        if max_length.is_some_and(|m| !(1..=4096).contains(&m))
            || min_length.is_some_and(|m| m > 4096)
        {
            return Err(invalid(format!(
                "variable {key}: invalid min_length/max_length"
            )));
        }
        if min_length.zip(max_length).is_some_and(|(a, b)| a > b) {
            return Err(invalid(format!(
                "variable {key}: min_length exceeds max_length"
            )));
        }
        let pattern = match obj.get("pattern") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) if s.len() <= 256 => {
                // Reject invalid patterns early.
                MiniRegex::parse(s)
                    .map_err(|e| invalid(format!("variable {key}: invalid pattern: {e}")))?;
                Some(s.clone())
            }
            Some(_) => {
                return Err(invalid(format!(
                    "variable {key}: pattern must be a string (max 256)"
                )));
            }
        };
        let options: Vec<String> = obj
            .get("options")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        if kind == VarType::Select && options.is_empty() {
            return Err(invalid(format!(
                "variable {key}: select requires non-empty options"
            )));
        }
        let generate = obj
            .get("generate")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let def = VariableDef {
            key: key.to_string(),
            label: label.to_string(),
            kind,
            required,
            default,
            min: num_field("min")?,
            max: num_field("max")?,
            min_length,
            max_length,
            pattern,
            options,
            generate,
        };
        if let Some(default) = &def.default {
            validate_one(&def, default)?;
        }
        out.push(def);
    }
    Ok(out)
}

fn reject_control(key: &str, value: &str) -> Result<()> {
    if value.len() > 4096 {
        return Err(invalid(format!("variable {key}: value too long")));
    }
    if value
        .chars()
        .any(|c| c == '\n' || c == '\r' || c == '\0' || c.is_control())
    {
        return Err(invalid(format!(
            "variable {key}: control characters are not allowed"
        )));
    }
    Ok(())
}

fn validate_one(def: &VariableDef, value: &Value) -> Result<()> {
    let key = &def.key;
    match def.kind {
        VarType::String | VarType::Secret => {
            let s = value
                .as_str()
                .ok_or_else(|| invalid(format!("variable {key}: must be a string")))?;
            reject_control(key, s)?;
            if let Some(min) = def.min_length
                && s.chars().count() < min
            {
                return Err(invalid(format!("variable {key}: minimum length is {min}")));
            }
            if let Some(max) = def.max_length
                && s.chars().count() > max
            {
                return Err(invalid(format!("variable {key}: maximum length is {max}")));
            }
            if let Some(pattern) = &def.pattern
                && !MiniRegex::parse(pattern)
                    .map_err(|e| invalid(format!("variable {key}: invalid pattern: {e}")))?
                    .is_full_match(s)
            {
                return Err(invalid(format!(
                    "variable {key}: value does not match pattern"
                )));
            }
            if def.kind == VarType::Secret && s.contains('\'') {
                return Err(invalid(format!(
                    "variable {key}: secret value must not contain single quotes"
                )));
            }
            Ok(())
        }
        VarType::Number => {
            let n = value
                .as_f64()
                .ok_or_else(|| invalid(format!("variable {key}: must be a number")))?;
            if !n.is_finite() {
                return Err(invalid(format!("variable {key}: must be finite")));
            }
            if let Some(min) = def.min
                && n < min
            {
                return Err(invalid(format!("variable {key}: must be >= {min}")));
            }
            if let Some(max) = def.max
                && n > max
            {
                return Err(invalid(format!("variable {key}: must be <= {max}")));
            }
            if let Some(pattern) = &def.pattern
                && !MiniRegex::parse(pattern)
                    .map_err(|e| invalid(format!("variable {key}: invalid pattern: {e}")))?
                    .is_full_match(&format_number(n))
            {
                return Err(invalid(format!(
                    "variable {key}: value does not match pattern"
                )));
            }
            Ok(())
        }
        VarType::Port => {
            let p = if let Some(n) = value.as_u64() {
                n
            } else if let Some(s) = value.as_str() {
                s.parse::<u64>()
                    .map_err(|_| invalid(format!("variable {key}: must be a port number")))?
            } else {
                return Err(invalid(format!("variable {key}: must be a port number")));
            };
            if p == 0 || p > 65535 {
                return Err(invalid(format!("variable {key}: port must be 1..65535")));
            }
            Ok(())
        }
        VarType::Boolean => {
            if !value.is_boolean() {
                return Err(invalid(format!("variable {key}: must be a boolean")));
            }
            Ok(())
        }
        VarType::Select => {
            let s = value
                .as_str()
                .ok_or_else(|| invalid(format!("variable {key}: must be a string")))?;
            if !def.options.iter().any(|o| o == s) {
                return Err(invalid(format!(
                    "variable {key}: value must be one of the allowed options"
                )));
            }
            Ok(())
        }
    }
}

fn format_number(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 9_007_199_254_740_992.0 {
        format!("{}", n as i64)
    } else {
        format!("{n}")
    }
}

/// Resolve defaults and validate all variables. Returns the full value map
/// (including secret plaintext values; callers must not persist/log them).
pub fn resolve_values(
    manifest: &Value,
    provided: &Map<String, Value>,
) -> Result<Map<String, Value>> {
    let defs = parse_variables(manifest)?;
    let known: HashSet<&str> = defs.iter().map(|d| d.key.as_str()).collect();
    for key in provided.keys() {
        if !known.contains(key.as_str()) {
            return Err(invalid(format!(
                "variable {key} is not declared in manifest"
            )));
        }
    }
    let mut out = Map::new();
    for def in &defs {
        let raw = match provided.get(&def.key) {
            Some(v) if !v.is_null() => Some(v.clone()),
            _ => def.default.clone(),
        };
        let Some(value) = raw else {
            if def.required {
                return Err(invalid(format!("variable {} is required", def.key)));
            }
            // Optional variables still need a value for template placeholders.
            match def.kind {
                VarType::Boolean => {
                    out.insert(def.key.clone(), Value::Bool(false));
                    continue;
                }
                VarType::Number => {
                    out.insert(def.key.clone(), Value::from(0));
                    continue;
                }
                VarType::Port => {
                    out.insert(def.key.clone(), Value::from(8080));
                    continue;
                }
                VarType::Select => {
                    let first = def.options.first().ok_or_else(|| {
                        invalid(format!("variable {}: select has no options", def.key))
                    })?;
                    out.insert(def.key.clone(), Value::String(first.clone()));
                    continue;
                }
                VarType::String | VarType::Secret => {
                    let empty = Value::String(String::new());
                    validate_one(def, &empty).map_err(|_| {
                        invalid(format!(
                            "variable {} has no value (provide a value or default)",
                            def.key
                        ))
                    })?;
                    out.insert(def.key.clone(), empty);
                    continue;
                }
            }
        };
        let mut value = value;
        if def.kind == VarType::Port
            && let Some(s) = value.as_str()
            && let Ok(n) = s.parse::<u64>()
        {
            value = Value::from(n);
        }
        if def.kind == VarType::Number
            && let Some(s) = value.as_str()
            && let Ok(n) = s.parse::<f64>()
        {
            value = Value::from(n);
        }
        if def.kind == VarType::Boolean
            && let Some(s) = value.as_str()
            && let Ok(b) = s.parse::<bool>()
        {
            value = Value::Bool(b);
        }
        validate_one(def, &value)?;
        out.insert(def.key.clone(), value);
    }
    Ok(out)
}

/// Variables that need a server-generated secret value.
pub fn secret_generators(manifest: &Value) -> Result<Vec<VariableDef>> {
    Ok(parse_variables(manifest)?
        .into_iter()
        .filter(|v| v.kind == VarType::Secret && v.generate)
        .collect())
}

pub fn secret_variable_keys(manifest: &Value) -> Result<Vec<String>> {
    Ok(parse_variables(manifest)?
        .into_iter()
        .filter(|v| v.kind == VarType::Secret)
        .map(|v| v.key)
        .collect())
}

fn check_placeholder_syntax(template: &str) -> Result<()> {
    if template.contains("{%") || template.contains("{#") || template.contains("{{!") {
        return Err(invalid(
            "unsupported template syntax (only {{ var }} placeholders allowed)",
        ));
    }
    let stripped = strip_placeholders(template)?;
    if stripped.contains("{{") || stripped.contains("}}") {
        return Err(invalid("malformed placeholder in compose template"));
    }
    Ok(())
}

fn strip_placeholders(template: &str) -> Result<String> {
    let bytes = template.as_bytes();
    let mut out = String::with_capacity(template.len());
    let mut i = 0;
    while i < bytes.len() {
        if i + 1 < bytes.len() && bytes[i] == b'{' && bytes[i + 1] == b'{' {
            let rest = &template[i + 2..];
            let end = rest
                .find("}}")
                .ok_or_else(|| invalid("unclosed placeholder in compose template"))?;
            let key = rest[..end].trim();
            if !valid_var_key(key) {
                return Err(invalid(format!("invalid placeholder {key:?}")));
            }
            i += 2 + end + 2;
        } else {
            let ch = template[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    Ok(out)
}

/// Validate template syntax/placeholders and Compose structure using sample values.
pub fn validate_template(compose: &str, manifest: &Value) -> Result<()> {
    check_placeholder_syntax(compose)?;
    if compose.len() > 128 * 1024 {
        return Err(invalid("compose template exceeds 128 KiB"));
    }
    let defs = parse_variables(manifest)?;
    let declared: HashMap<&str, &VariableDef> = defs.iter().map(|d| (d.key.as_str(), d)).collect();
    let mut provided = Map::new();
    for def in &defs {
        let sample = match def.kind {
            VarType::Boolean => Value::Bool(false),
            VarType::Number => Value::from(def.min.unwrap_or(1.0)),
            VarType::Port => Value::from(8080u64),
            VarType::Select => Value::String(
                def.options
                    .first()
                    .cloned()
                    .unwrap_or_else(|| "sample".into()),
            ),
            VarType::Secret => Value::String("sample-secret-value".into()),
            VarType::String => Value::String("sample-value".into()),
        };
        provided.insert(def.key.clone(), sample);
    }
    // Validate placeholder declarations and secret placement first.
    let keys = placeholder_keys(compose)?;
    for key in &keys {
        let def = declared
            .get(key.as_str())
            .ok_or_else(|| invalid(format!("placeholder {key} is not declared in variables")))?;
        if def.kind == VarType::Secret {
            let mut found_env_line = false;
            for line in compose.lines() {
                if line.contains(&format!("{{{{{key}}}}}"))
                    || line
                        .split("{{")
                        .skip(1)
                        .any(|part| part.split("}}").next().map(str::trim) == Some(key.as_str()))
                {
                    let trimmed = line.trim();
                    if trimmed.starts_with('#') || !line.contains(':') {
                        return Err(invalid(format!(
                            "secret placeholder {key} must be used in an environment value"
                        )));
                    }
                    found_env_line = true;
                }
            }
            if !found_env_line {
                return Err(invalid(format!(
                    "secret placeholder {key} must be used in an environment value"
                )));
            }
        }
    }
    // Use sample values to validate rendered compose structure. Secret values
    // are replaced with env references just like real rendering.
    let rendered = render_template(compose, manifest, &provided)?;
    validate_compose(&rendered.compose_yaml)?;
    Ok(())
}

fn placeholder_keys(template: &str) -> Result<Vec<String>> {
    let bytes = template.as_bytes();
    let mut keys = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if i + 1 < bytes.len() && bytes[i] == b'{' && bytes[i + 1] == b'{' {
            let rest = &template[i + 2..];
            let end = rest
                .find("}}")
                .ok_or_else(|| invalid("unclosed placeholder in compose template"))?;
            let key = rest[..end].trim();
            if !valid_var_key(key) {
                return Err(invalid(format!("invalid placeholder {key:?}")));
            }
            keys.push(key.to_string());
            i += 2 + end + 2;
        } else {
            let ch = template[i..].chars().next().unwrap();
            i += ch.len_utf8();
        }
    }
    Ok(keys)
}

#[derive(Debug, Clone)]
pub struct RenderedStack {
    pub compose_yaml: String,
    /// Secret values keyed by environment variable name (`RSPANEL_SECRET_<key>`).
    pub env: BTreeMap<String, String>,
}

fn json_escape_inner(s: &str) -> Result<String> {
    let quoted = serde_json::to_string(s)
        .map_err(|e| invalid(format!("failed to escape variable value: {e}")))?;
    Ok(quoted[1..quoted.len() - 1].to_string())
}

fn plain_safe(s: &str) -> bool {
    !s.is_empty()
        && s.chars().all(|c| {
            c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '/' | ':' | '@' | '+')
        })
}

pub fn render_template(
    template: &str,
    manifest: &Value,
    values: &Map<String, Value>,
) -> Result<RenderedStack> {
    check_placeholder_syntax(template)?;
    let defs = parse_variables(manifest)?;
    let by_key: HashMap<&str, &VariableDef> = defs.iter().map(|d| (d.key.as_str(), d)).collect();
    for key in values.keys() {
        if !by_key.contains_key(key.as_str()) {
            return Err(invalid(format!(
                "variable {key} is not declared in manifest"
            )));
        }
    }
    let bytes = template.as_bytes();
    let mut out = String::with_capacity(template.len() + 64);
    let mut env = BTreeMap::new();
    let mut i = 0usize;
    // Track YAML scalar quote context and comment lines.
    let mut in_single = false;
    let mut in_double = false;
    let mut in_comment = false;
    let mut prev_ws = true;
    while i < bytes.len() {
        if i + 1 < bytes.len() && bytes[i] == b'{' && bytes[i + 1] == b'{' {
            let rest = &template[i + 2..];
            let end = rest
                .find("}}")
                .ok_or_else(|| invalid("unclosed placeholder in compose template"))?;
            let key = rest[..end].trim();
            let def = by_key.get(key).ok_or_else(|| {
                invalid(format!("placeholder {key} is not declared in variables"))
            })?;
            let value = values
                .get(key)
                .ok_or_else(|| invalid(format!("variable {key} has no value")))?;
            validate_one(def, value)?;
            match def.kind {
                VarType::Secret => {
                    if in_single {
                        return Err(invalid(format!(
                            "secret placeholder {key} must not be single-quoted"
                        )));
                    }
                    let env_key = format!("RSPANEL_SECRET_{key}");
                    let secret = value
                        .as_str()
                        .ok_or_else(|| invalid(format!("variable {key} must be a string")))?;
                    env.insert(env_key.clone(), secret.to_string());
                    if in_comment {
                        out.push_str(&format!("{{{{ {key} }}}}"));
                    } else {
                        out.push_str(&format!("${{{env_key}}}"));
                    }
                }
                _ => {
                    let text = match def.kind {
                        VarType::Number => format_number(value.as_f64().unwrap_or(0.0)),
                        VarType::Port => value.as_u64().unwrap_or(0).to_string(),
                        VarType::Boolean => {
                            if value.as_bool().unwrap_or(false) {
                                "true".into()
                            } else {
                                "false".into()
                            }
                        }
                        _ => value.as_str().unwrap_or("").to_string(),
                    };
                    if in_comment {
                        out.push_str(&format!("{{{{ {key} }}}}"));
                    } else if in_double {
                        out.push_str(&json_escape_inner(&text)?);
                    } else if in_single {
                        out.push_str(&text.replace('\'', "''"));
                    } else {
                        let raw_safe =
                            matches!(def.kind, VarType::Number | VarType::Port | VarType::Boolean);
                        if raw_safe || plain_safe(&text) {
                            out.push_str(&text);
                        } else {
                            return Err(invalid(format!(
                                "variable {key} contains characters that require quoting in the template"
                            )));
                        }
                    }
                }
            }
            i += 2 + end + 2;
            prev_ws = false;
            continue;
        }
        let ch = template[i..].chars().next().unwrap();
        out.push(ch);
        if ch == '\n' {
            in_comment = false;
            // Quotes do not span lines in our restricted templates; close them
            // defensively if a template left one open.
            in_single = false;
            in_double = false;
        } else if in_comment {
            // still comment
        } else if in_single {
            if ch == '\'' {
                in_single = false;
            }
        } else if in_double {
            if ch == '\\' {
                i += ch.len_utf8();
                if i < bytes.len() {
                    let next = template[i..].chars().next().unwrap();
                    out.push(next);
                    i += next.len_utf8();
                    continue;
                }
                continue;
            } else if ch == '"' {
                in_double = false;
            }
        } else if ch == '\'' {
            in_single = true;
        } else if ch == '"' {
            in_double = true;
        } else if ch == '#' && prev_ws {
            in_comment = true;
        }
        prev_ws = ch.is_whitespace();
        i += ch.len_utf8();
    }
    validate_compose(&out)?;
    Ok(RenderedStack {
        compose_yaml: out,
        env,
    })
}

#[derive(Debug, Clone)]
pub struct ComposeSummary {
    pub services: Vec<String>,
}

const ALLOWED_TOP: &[&str] = &["services", "volumes", "networks"];
const ALLOWED_SERVICE: &[&str] = &[
    "image",
    "restart",
    "ports",
    "environment",
    "volumes",
    "command",
    "entrypoint",
    "healthcheck",
    "depends_on",
    "labels",
    "hostname",
    "user",
    "working_dir",
    "tmpfs",
    "read_only",
    "stop_grace_period",
];
const DENIED_SERVICE: &[&str] = &[
    "build",
    "privileged",
    "cap_add",
    "cap_drop",
    "devices",
    "pid",
    "ipc",
    "uts",
    "userns_mode",
    "sysctls",
    "security_opt",
    "cgroup_parent",
    "volumes_from",
    "external_links",
    "links",
    "extends",
];

fn validate_mapping_keys(
    map: &serde_yaml::Mapping,
    allowed: &[&str],
    denied: &[&str],
    what: &str,
) -> Result<()> {
    for key in map.keys() {
        let k = key
            .as_str()
            .ok_or_else(|| compose_err(format!("{what}: mapping keys must be strings")))?;
        if denied.contains(&k) {
            return Err(compose_err(format!(
                "{what}: forbidden compose setting '{k}'"
            )));
        }
        if !allowed.contains(&k) {
            return Err(compose_err(format!(
                "{what}: unsupported compose key '{k}'"
            )));
        }
    }
    Ok(())
}

pub fn validate_compose(yaml: &str) -> Result<ComposeSummary> {
    let doc: serde_yaml::Value =
        serde_yaml::from_str(yaml).map_err(|e| compose_err(format!("invalid YAML: {e}")))?;
    let top = doc
        .as_mapping()
        .ok_or_else(|| compose_err("compose document must be a mapping"))?;
    validate_mapping_keys(top, ALLOWED_TOP, &[], "compose")?;
    let services = top
        .get(serde_yaml::Value::String("services".into()))
        .and_then(serde_yaml::Value::as_mapping)
        .ok_or_else(|| compose_err("services must be a non-empty mapping"))?;
    if services.is_empty() {
        return Err(compose_err("services must be a non-empty mapping"));
    }
    if services.len() > 50 {
        return Err(compose_err("too many services (max 50)"));
    }
    let mut named_volumes: HashSet<String> = HashSet::new();
    if let Some(vols) = top.get(serde_yaml::Value::String("volumes".into())) {
        if vols.is_null() {
        } else {
            let vm = vols
                .as_mapping()
                .ok_or_else(|| compose_err("volumes must be a mapping"))?;
            for key in vm.keys() {
                let name = key
                    .as_str()
                    .ok_or_else(|| compose_err("volume names must be strings"))?;
                if !valid_service_name(name) {
                    return Err(compose_err(format!("invalid volume name '{name}'")));
                }
                named_volumes.insert(name.to_string());
            }
        }
    }
    if let Some(nets) = top.get(serde_yaml::Value::String("networks".into()))
        && !nets.is_null()
        && !nets.is_mapping()
    {
        return Err(compose_err("networks must be a mapping"));
    }
    let mut names = Vec::new();
    for (svc_key, svc_val) in services {
        let svc_name = svc_key
            .as_str()
            .ok_or_else(|| compose_err("service names must be strings"))?;
        if !valid_service_name(svc_name) {
            return Err(compose_err(format!("invalid service name '{svc_name}'")));
        }
        let svc = svc_val
            .as_mapping()
            .ok_or_else(|| compose_err(format!("service {svc_name} must be a mapping")))?;
        validate_mapping_keys(
            svc,
            ALLOWED_SERVICE,
            DENIED_SERVICE,
            &format!("service {svc_name}"),
        )?;
        let image = svc
            .get(serde_yaml::Value::String("image".into()))
            .and_then(serde_yaml::Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| compose_err(format!("service {svc_name} requires image")))?;
        if image.len() > 512
            || !image.chars().all(|c| {
                c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '/' | ':' | '@' | '+')
            })
        {
            return Err(compose_err(format!(
                "service {svc_name}: invalid image reference"
            )));
        }
        if let Some(restart) = svc.get(serde_yaml::Value::String("restart".into())) {
            let r = restart.as_str().ok_or_else(|| {
                compose_err(format!("service {svc_name}: restart must be a string"))
            })?;
            let valid = matches!(r, "no" | "always" | "unless-stopped" | "on-failure")
                || r.strip_prefix("on-failure:")
                    .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()));
            if !valid {
                return Err(compose_err(format!(
                    "service {svc_name}: invalid restart policy"
                )));
            }
        }
        if let Some(ports) = svc.get(serde_yaml::Value::String("ports".into())) {
            let arr = ports
                .as_sequence()
                .ok_or_else(|| compose_err(format!("service {svc_name}: ports must be a list")))?;
            if arr.len() > 64 {
                return Err(compose_err(format!("service {svc_name}: too many ports")));
            }
            for p in arr {
                validate_port(p, svc_name)?;
            }
        }
        if let Some(vols) = svc.get(serde_yaml::Value::String("volumes".into())) {
            let arr = vols.as_sequence().ok_or_else(|| {
                compose_err(format!("service {svc_name}: volumes must be a list"))
            })?;
            for vol in arr {
                let s = vol.as_str().ok_or_else(|| {
                    compose_err(format!("service {svc_name}: volume entry must be a string"))
                })?;
                if s.len() > 512 || s.contains("docker.sock") || s.contains('\\') {
                    return Err(compose_err(format!(
                        "service {svc_name}: forbidden volume mount '{s}'"
                    )));
                }
                let src = s.split(':').next().unwrap_or("");
                if src.is_empty() || src.starts_with('/') || src.contains("..") {
                    return Err(compose_err(format!(
                        "service {svc_name}: host bind mount is forbidden: '{s}'"
                    )));
                }
                let relative_data = src.starts_with("./")
                    && src
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '/'));
                if !named_volumes.contains(src) && !relative_data {
                    return Err(compose_err(format!(
                        "service {svc_name}: volume source must be a declared named volume: '{src}'"
                    )));
                }
            }
        }
        if let Some(env) = svc.get(serde_yaml::Value::String("environment".into())) {
            match env {
                serde_yaml::Value::Mapping(m) => {
                    if m.len() > 128 {
                        return Err(compose_err(format!(
                            "service {svc_name}: too many environment entries"
                        )));
                    }
                    for (k, v) in m {
                        let key = k.as_str().ok_or_else(|| {
                            compose_err(format!(
                                "service {svc_name}: environment key must be a string"
                            ))
                        })?;
                        if !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                            || key.is_empty()
                        {
                            return Err(compose_err(format!(
                                "service {svc_name}: invalid environment key '{key}'"
                            )));
                        }
                        if !(v.is_string() || v.is_number() || v.is_bool() || v.is_null()) {
                            return Err(compose_err(format!(
                                "service {svc_name}: invalid environment value for {key}"
                            )));
                        }
                    }
                }
                serde_yaml::Value::Sequence(seq) => {
                    if seq.len() > 128 {
                        return Err(compose_err(format!(
                            "service {svc_name}: too many environment entries"
                        )));
                    }
                    for item in seq {
                        let s = item.as_str().ok_or_else(|| {
                            compose_err(format!(
                                "service {svc_name}: environment entries must be strings"
                            ))
                        })?;
                        if s.is_empty() || !s.contains('=') {
                            return Err(compose_err(format!(
                                "service {svc_name}: environment entry must be KEY=VALUE"
                            )));
                        }
                    }
                }
                _ => {
                    return Err(compose_err(format!(
                        "service {svc_name}: environment must be a mapping or list"
                    )));
                }
            }
        }
        for key in ["labels", "depends_on"] {
            if let Some(v) = svc.get(serde_yaml::Value::String(key.into())) {
                let ok = v.is_mapping()
                    || v.as_sequence()
                        .is_some_and(|a| a.iter().all(|x| x.is_string()));
                if !ok {
                    return Err(compose_err(format!(
                        "service {svc_name}: {key} must be a mapping or string list"
                    )));
                }
            }
        }
        for key in ["command", "entrypoint"] {
            if let Some(v) = svc.get(serde_yaml::Value::String(key.into())) {
                let ok = v.is_string()
                    || v.as_sequence().is_some_and(|a| {
                        a.iter()
                            .all(|x| x.is_string() || x.is_number() || x.is_bool())
                    });
                if !ok {
                    return Err(compose_err(format!(
                        "service {svc_name}: {key} must be a string or scalar list"
                    )));
                }
            }
        }
        if let Some(hc) = svc.get(serde_yaml::Value::String("healthcheck".into()))
            && !hc.is_null()
        {
            let hm = hc.as_mapping().ok_or_else(|| {
                compose_err(format!("service {svc_name}: healthcheck must be a mapping"))
            })?;
            let allowed = [
                "test",
                "interval",
                "timeout",
                "retries",
                "start_period",
                "start_interval",
                "disable",
            ];
            for k in hm.keys() {
                let name = k.as_str().unwrap_or("");
                if !allowed.contains(&name) {
                    return Err(compose_err(format!(
                        "service {svc_name}: unsupported healthcheck key '{name}'"
                    )));
                }
            }
        }
        if let Some(tmpfs) = svc.get(serde_yaml::Value::String("tmpfs".into())) {
            let ok = tmpfs.is_string()
                || tmpfs
                    .as_sequence()
                    .is_some_and(|a| a.iter().all(|x| x.is_string()));
            if !ok {
                return Err(compose_err(format!(
                    "service {svc_name}: tmpfs must be a string or string list"
                )));
            }
        }
        if let Some(ro) = svc.get(serde_yaml::Value::String("read_only".into()))
            && !ro.is_bool()
        {
            return Err(compose_err(format!(
                "service {svc_name}: read_only must be boolean"
            )));
        }
        names.push(svc_name.to_string());
    }
    Ok(ComposeSummary { services: names })
}

fn validate_port(p: &serde_yaml::Value, svc_name: &str) -> Result<()> {
    if let Some(n) = p.as_u64() {
        if n == 0 || n > 65535 {
            return Err(compose_err(format!(
                "service {svc_name}: invalid port mapping '{n}'"
            )));
        }
        return Ok(());
    }
    let s = p
        .as_str()
        .ok_or_else(|| compose_err(format!("service {svc_name}: invalid port mapping")))?;
    if s.len() > 128 || s.chars().any(|c| c.is_whitespace()) {
        return Err(compose_err(format!(
            "service {svc_name}: invalid port mapping '{s}'"
        )));
    }
    let base = s.split('/').next().unwrap_or("");
    if let Some(proto) = s.split('/').nth(1)
        && !matches!(proto, "tcp" | "udp" | "sctp")
    {
        return Err(compose_err(format!(
            "service {svc_name}: invalid port protocol in '{s}'"
        )));
    }
    let parts: Vec<&str> = base.split(':').collect();
    if parts.len() > 2 {
        return Err(compose_err(format!(
            "service {svc_name}: invalid port mapping '{s}'"
        )));
    }
    for part in &parts {
        let n: u32 = part
            .parse()
            .map_err(|_| compose_err(format!("service {svc_name}: invalid port mapping '{s}'")))?;
        if n == 0 || n > 65535 {
            return Err(compose_err(format!(
                "service {svc_name}: port out of range in '{s}'"
            )));
        }
    }
    Ok(())
}

// ---------- constrained regular expression engine ----------
//
// Supports the safe subset used by store manifests: anchors, alternation,
// groups, character classes/ranges/negation, escapes (\d\w\s\, etc.), '.',
// and quantifiers * + ? {m} {m,} {m,n}. No lookaround or backreferences.

#[derive(Debug, Clone)]
pub struct MiniRegex {
    ast: RNode,
}

#[derive(Debug, Clone)]
enum RNode {
    Alt(Vec<RNode>),
    Seq(Vec<RNode>),
    Repeat {
        node: Box<RNode>,
        min: usize,
        max: Option<usize>,
    },
    Class(CharClass),
    Any,
    AnchorStart,
    AnchorEnd,
}

#[derive(Debug, Clone)]
struct CharClass {
    negate: bool,
    items: Vec<ClassItem>,
}
#[derive(Debug, Clone)]
enum ClassItem {
    Char(char),
    Range(char, char),
    Digit,
    Word,
    Space,
}

impl CharClass {
    fn matches(&self, c: char) -> bool {
        let hit = self.items.iter().any(|i| match i {
            ClassItem::Char(x) => *x == c,
            ClassItem::Range(a, b) => c >= *a && c <= *b,
            ClassItem::Digit => c.is_ascii_digit(),
            ClassItem::Word => c.is_ascii_alphanumeric() || c == '_',
            ClassItem::Space => c.is_whitespace(),
        });
        if self.negate { !hit } else { hit }
    }
}

struct RParser<'a> {
    chars: Vec<char>,
    pos: usize,
    _src: &'a str,
}

impl<'a> RParser<'a> {
    fn new(src: &'a str) -> Self {
        Self {
            chars: src.chars().collect(),
            pos: 0,
            _src: src,
        }
    }
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }
    fn next(&mut self) -> Option<char> {
        let c = self.peek();
        if c.is_some() {
            self.pos += 1;
        }
        c
    }
    fn parse_alt(&mut self) -> std::result::Result<RNode, String> {
        let mut branches = vec![self.parse_seq()?];
        while self.peek() == Some('|') {
            self.next();
            branches.push(self.parse_seq()?);
        }
        if branches.len() == 1 {
            Ok(branches.pop().unwrap())
        } else {
            Ok(RNode::Alt(branches))
        }
    }
    fn parse_seq(&mut self) -> std::result::Result<RNode, String> {
        let mut items = Vec::new();
        while let Some(c) = self.peek() {
            if c == '|' || c == ')' {
                break;
            }
            items.push(self.parse_quantified()?);
        }
        if items.len() == 1 {
            Ok(items.pop().unwrap())
        } else {
            Ok(RNode::Seq(items))
        }
    }
    fn parse_quantified(&mut self) -> std::result::Result<RNode, String> {
        let atom = self.parse_atom()?;
        let mut node = atom;
        loop {
            match self.peek() {
                Some('*') => {
                    self.next();
                    node = RNode::Repeat {
                        node: Box::new(node),
                        min: 0,
                        max: None,
                    };
                }
                Some('+') => {
                    self.next();
                    node = RNode::Repeat {
                        node: Box::new(node),
                        min: 1,
                        max: None,
                    };
                }
                Some('?') => {
                    self.next();
                    node = RNode::Repeat {
                        node: Box::new(node),
                        min: 0,
                        max: Some(1),
                    };
                }
                Some('{') => {
                    self.next();
                    let start = self.pos;
                    while self.peek().is_some_and(|c| c.is_ascii_digit()) {
                        self.next();
                    }
                    let min_s: String = self.chars[start..self.pos].iter().collect();
                    if min_s.is_empty() || min_s.len() > 4 {
                        return Err("invalid quantifier".into());
                    }
                    let min: usize = min_s.parse().map_err(|_| "invalid quantifier")?;
                    let max = match self.peek() {
                        Some('}') => {
                            self.next();
                            Some(min)
                        }
                        Some(',') => {
                            self.next();
                            let start2 = self.pos;
                            while self.peek().is_some_and(|c| c.is_ascii_digit()) {
                                self.next();
                            }
                            let max_s: String = self.chars[start2..self.pos].iter().collect();
                            if self.next() != Some('}') {
                                return Err("unclosed quantifier".into());
                            }
                            if max_s.is_empty() {
                                None
                            } else {
                                if max_s.len() > 4 {
                                    return Err("quantifier too large".into());
                                }
                                let m: usize = max_s.parse().map_err(|_| "invalid quantifier")?;
                                if m < min {
                                    return Err("invalid quantifier range".into());
                                }
                                Some(m)
                            }
                        }
                        _ => return Err("invalid quantifier".into()),
                    };
                    if min > 512 || max.is_some_and(|m| m > 512) {
                        return Err("quantifier too large".into());
                    }
                    node = RNode::Repeat {
                        node: Box::new(node),
                        min,
                        max,
                    };
                }
                _ => break,
            }
        }
        Ok(node)
    }
    fn parse_atom(&mut self) -> std::result::Result<RNode, String> {
        match self.next() {
            Some('^') => Ok(RNode::AnchorStart),
            Some('$') => Ok(RNode::AnchorEnd),
            Some('.') => Ok(RNode::Any),
            Some('(') => {
                if self.peek() == Some('?') {
                    return Err("unsupported group construct".into());
                }
                let inner = self.parse_alt()?;
                if self.next() != Some(')') {
                    return Err("unclosed group".into());
                }
                Ok(inner)
            }
            Some('[') => self.parse_class(),
            Some('\\') => {
                let c = self.next().ok_or("dangling escape")?;
                match c {
                    'd' => Ok(RNode::Class(CharClass {
                        negate: false,
                        items: vec![ClassItem::Digit],
                    })),
                    'w' => Ok(RNode::Class(CharClass {
                        negate: false,
                        items: vec![ClassItem::Word],
                    })),
                    's' => Ok(RNode::Class(CharClass {
                        negate: false,
                        items: vec![ClassItem::Space],
                    })),
                    'D' => Ok(RNode::Class(CharClass {
                        negate: true,
                        items: vec![ClassItem::Digit],
                    })),
                    'W' => Ok(RNode::Class(CharClass {
                        negate: true,
                        items: vec![ClassItem::Word],
                    })),
                    'S' => Ok(RNode::Class(CharClass {
                        negate: true,
                        items: vec![ClassItem::Space],
                    })),
                    c => Ok(RNode::Class(CharClass {
                        negate: false,
                        items: vec![ClassItem::Char(c)],
                    })),
                }
            }
            Some(c @ ('*' | '+' | '?')) => Err(format!("unexpected quantifier '{c}'")),
            Some(c) => Ok(RNode::Class(CharClass {
                negate: false,
                items: vec![ClassItem::Char(c)],
            })),
            None => Err("unexpected end of pattern".into()),
        }
    }
    fn parse_class(&mut self) -> std::result::Result<RNode, String> {
        let negate = if self.peek() == Some('^') {
            self.next();
            true
        } else {
            false
        };
        let mut items = Vec::new();
        let mut first = true;
        loop {
            let Some(c) = self.next() else {
                return Err("unclosed character class".into());
            };
            if c == ']' && !first {
                break;
            }
            first = false;
            let item = if c == '\\' {
                let e = self.next().ok_or("dangling escape")?;
                match e {
                    'd' => ClassItem::Digit,
                    'w' => ClassItem::Word,
                    's' => ClassItem::Space,
                    other => ClassItem::Char(other),
                }
            } else if c == '-' && !items.is_empty() && self.peek() != Some(']') {
                // handled below as range if previous is Char
                let Some(next_c) = self.next() else {
                    return Err("unclosed character class".into());
                };
                if let Some(ClassItem::Char(prev)) = items.pop() {
                    if matches!(prev, '\0') {
                        return Err("invalid range".into());
                    }
                    items.push(ClassItem::Range(prev, next_c));
                    continue;
                } else {
                    return Err("invalid class range".into());
                }
            } else {
                ClassItem::Char(c)
            };
            if let ClassItem::Char(a) = item
                && self.peek() == Some('-')
                && self.chars.get(self.pos + 1).is_some_and(|c| *c != ']')
            {
                self.next(); // '-'
                let b = self.next().ok_or("unclosed character class")?;
                if b < a {
                    return Err("invalid class range".into());
                }
                items.push(ClassItem::Range(a, b));
            } else {
                items.push(item);
            }
        }
        Ok(RNode::Class(CharClass { negate, items }))
    }
}

struct Matcher<'a> {
    input: Vec<char>,
    budget: usize,
    _src: &'a str,
}

impl<'a> Matcher<'a> {
    fn match_node(&mut self, node: &RNode, pos: usize) -> Vec<usize> {
        if self.budget == 0 {
            return Vec::new();
        }
        self.budget -= 1;
        match node {
            RNode::AnchorStart => {
                if pos == 0 {
                    vec![pos]
                } else {
                    vec![]
                }
            }
            RNode::AnchorEnd => {
                if pos == self.input.len() {
                    vec![pos]
                } else {
                    vec![]
                }
            }
            RNode::Any => {
                if pos < self.input.len() && self.input[pos] != '\n' {
                    vec![pos + 1]
                } else {
                    vec![]
                }
            }
            RNode::Class(cc) => {
                if pos < self.input.len() && cc.matches(self.input[pos]) {
                    vec![pos + 1]
                } else {
                    vec![]
                }
            }
            RNode::Seq(items) => {
                let mut positions = vec![pos];
                for item in items {
                    let mut next_positions = Vec::new();
                    for p in positions {
                        for np in self.match_node(item, p) {
                            if !next_positions.contains(&np) {
                                next_positions.push(np);
                            }
                        }
                    }
                    if next_positions.is_empty() {
                        return Vec::new();
                    }
                    positions = next_positions;
                }
                positions
            }
            RNode::Alt(branches) => {
                let mut positions = Vec::new();
                for b in branches {
                    for np in self.match_node(b, pos) {
                        if !positions.contains(&np) {
                            positions.push(np);
                        }
                    }
                }
                positions
            }
            RNode::Repeat { node, min, max } => {
                // BFS by repetition count.
                let mut results = Vec::new();
                let mut current = vec![pos];
                if *min == 0 {
                    results.push(pos);
                }
                let limit = max.unwrap_or(self.input.len() + 1);
                let mut count = 0usize;
                while !current.is_empty() && count < limit {
                    count += 1;
                    let mut next = Vec::new();
                    for p in &current {
                        for np in self.match_node(node, *p) {
                            if np == *p && max.is_none() {
                                continue;
                            }
                            if !next.contains(&np) {
                                next.push(np);
                            }
                        }
                    }
                    if count >= *min {
                        for p in &next {
                            if !results.contains(p) {
                                results.push(*p);
                            }
                        }
                    }
                    current = next;
                    if count > self.input.len() + 1 {
                        break;
                    }
                }
                results
            }
        }
    }
}

impl MiniRegex {
    pub fn parse(pattern: &str) -> std::result::Result<Self, String> {
        if pattern.len() > 256 {
            return Err("pattern too long".into());
        }
        let mut parser = RParser::new(pattern);
        let ast = parser.parse_alt()?;
        if parser.pos != parser.chars.len() {
            return Err("unexpected trailing pattern characters".into());
        }
        Ok(Self { ast })
    }

    pub fn is_full_match(&self, text: &str) -> bool {
        if text.len() > 8192 {
            return false;
        }
        let mut matcher = Matcher {
            input: text.chars().collect(),
            budget: 200_000,
            _src: text,
        };
        matcher
            .match_node(&self.ast, 0)
            .into_iter()
            .any(|end| end == matcher.input.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn manifest() -> Value {
        json!({
            "schema_version": 1,
            "id": "demo",
            "name": "Demo",
            "version": "1.0.0",
            "summary": "Demo",
            "categories": ["tools"],
            "min_rspanel_version": "0.1.0",
            "variables": [
                {"key":"port","label":"Port","type":"port","default":8080,"required":true},
                {"key":"password","label":"Password","type":"secret","required":true,"generate":true,"min_length":8},
                {"key":"maxmemory","label":"Max","type":"string","default":"256mb","pattern":"^[0-9]+(mb|gb)$"},
                {"key":"mode","label":"Mode","type":"select","options":["fast","safe"],"default":"fast"}
            ],
            "compose": {"template": "compose.yaml.tmpl", "primary_service": "web"}
        })
    }

    #[test]
    fn regex_subset_matches_manifest_patterns() {
        let r = MiniRegex::parse("^[a-z][a-z0-9_]{1,40}$").unwrap();
        assert!(r.is_full_match("postgres"));
        assert!(r.is_full_match("a1"));
        assert!(!r.is_full_match("A1"));
        assert!(!r.is_full_match("a"));
        let r2 = MiniRegex::parse("^[0-9]+(mb|gb)$").unwrap();
        assert!(r2.is_full_match("256mb"));
        assert!(r2.is_full_match("4gb"));
        assert!(!r2.is_full_match("4tb"));
        assert!(MiniRegex::parse("[unclosed").is_err());
    }

    #[test]
    fn resolves_and_validates_values() {
        let m = manifest();
        let mut provided = Map::new();
        provided.insert("password".into(), json!("supersecret1"));
        let vals = resolve_values(&m, &provided).unwrap();
        assert_eq!(vals["port"], json!(8080));
        assert_eq!(vals["maxmemory"], json!("256mb"));
        provided.insert("port".into(), json!(70000));
        assert!(resolve_values(&m, &provided).is_err());
        provided.insert("port".into(), json!(8080));
        provided.insert("maxmemory".into(), json!("999tb"));
        assert!(resolve_values(&m, &provided).is_err());
        provided.remove("password");
        assert!(resolve_values(&m, &provided).is_err());
    }

    #[test]
    fn renders_secret_as_env_reference_and_validates_compose() {
        let m = manifest();
        let tpl = "services:\n  web:\n    image: nginx:1.25-alpine\n    ports:\n      - \"{{ port }}:80\"\n    environment:\n      PASSWORD: \"{{ password }}\"\n      MODE: \"{{ mode }}\"\nvolumes: {}\n";
        validate_template(tpl, &m).unwrap();
        let mut values = Map::new();
        values.insert("port".into(), json!(8080));
        values.insert("password".into(), json!("s3cr3tvalue"));
        values.insert("maxmemory".into(), json!("256mb"));
        values.insert("mode".into(), json!("fast"));
        let rendered = render_template(tpl, &m, &values).unwrap();
        assert!(!rendered.compose_yaml.contains("s3cr3tvalue"));
        assert!(rendered.compose_yaml.contains("${RSPANEL_SECRET_password}"));
        assert_eq!(
            rendered
                .env
                .get("RSPANEL_SECRET_password")
                .map(String::as_str),
            Some("s3cr3tvalue")
        );
        assert_eq!(rendered.compose_yaml.matches("8080").count(), 1);
    }

    #[test]
    fn rejects_unsafe_compose() {
        let m = manifest();
        let tpl = "services:\n  web:\n    image: nginx:1.25-alpine\n    privileged: true\n";
        assert!(validate_template(tpl, &m).is_err());
        let tpl2 = "services:\n  web:\n    image: nginx:1.25-alpine\n    volumes:\n      - \"/var/run/docker.sock:/var/run/docker.sock\"\n";
        assert!(validate_template(tpl2, &m).is_err());
        let tpl3 = "services:\n  web:\n    build: .\n    image: nginx:1.25-alpine\n";
        assert!(validate_template(tpl3, &m).is_err());
        let tpl4 = "services:\n  web:\n    image: nginx:1.25-alpine\n    volumes:\n      - \"data:/data\"\nvolumes:\n  data: {}\n";
        assert!(validate_template(tpl4, &m).is_ok());
        // Unquoted string placeholder with unsafe characters must be rejected.
        let m2 =
            json!({"variables":[{"key":"name","label":"Name","type":"string","default":"ok"}]});
        let vals = resolve_values(&m2, &Map::new()).unwrap();
        assert!(
            render_template(
                "services:\n  web:\n    image: nginx\n    hostname: {{ name }}\n",
                &m2,
                &vals
            )
            .is_ok()
        );
        let mut bad = Map::new();
        bad.insert("name".into(), json!("bad: value\n"));
        assert!(
            render_template(
                "services:\n  web:\n    image: nginx\n    hostname: {{ name }}\n",
                &m2,
                &bad
            )
            .is_err()
        );
    }

    #[test]
    fn secret_in_single_quotes_rejected() {
        let m = manifest();
        let tpl =
            "services:\n  web:\n    image: nginx\n    environment:\n      PASS: '{{ password }}'\n";
        assert!(validate_template(tpl, &m).is_err());
    }
}
