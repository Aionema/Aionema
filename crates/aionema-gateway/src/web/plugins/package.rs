//! Declarative native packages. Parsing or installing never imports Python.
use super::*;
use aionema_runtime::ToolParameter;
use std::collections::{BTreeMap, BTreeSet};

pub(super) const EXAMPLE: &str = "aionema.starlight";
pub(super) type Config = BTreeMap<String, Value>;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Component {
    pub kind: String,
    pub name: String,
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order: Option<i32>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub delivered_only: bool,
    #[serde(
        default,
        deserialize_with = "parameters",
        skip_serializing_if = "Option::is_none"
    )]
    pub parameters: Option<Vec<ToolParameter>>,
    /// Optional debug input. This is never included in the live model menu.
    #[serde(
        default,
        deserialize_with = "argument_example",
        skip_serializing_if = "Option::is_none"
    )]
    pub argument_example: Option<Value>,
}

fn argument_example<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Option<Value>, D::Error> {
    serde_json::Map::<String, Value>::deserialize(input).map(|values| Some(Value::Object(values)))
}

// Omission keeps a tool manual. An explicit array (even empty) opts in.
fn parameters<'de, D: serde::Deserializer<'de>>(
    input: D,
) -> Result<Option<Vec<ToolParameter>>, D::Error> {
    Vec::deserialize(input).map(Some)
}

pub(super) fn subscription(kind: &str) -> bool {
    matches!(kind, "message_observed" | "delivery_recorded")
}
pub(super) fn candidate_filter(kind: &str) -> bool {
    matches!(kind, "filter_recall" | "filter_learning")
}
pub(super) fn hook(kind: &str) -> bool {
    candidate_filter(kind)
        || matches!(
            kind,
            "filter_history" | "before_plan" | "after_reply" | "before_send"
        )
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Setting {
    pub key: String,
    pub label: String,
    pub kind: String,
    pub default: Value,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Manifest {
    pub format: String,
    pub id: String,
    pub name: String,
    pub version: String,
    pub author: String,
    pub license: String,
    pub description: String,
    pub tags: Vec<String>,
    pub components: Vec<Component>,
    pub settings: Vec<Setting>,
    pub capabilities: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dependencies: Vec<dependencies::Dependency>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Runtime {
    pub protocol: u8,
    pub version: String,
    pub source: String,
    pub sha256: String,
}

impl Runtime {
    fn valid(&self) -> bool {
        self.protocol == 1
            && version(&self.version).is_some_and(|(core, rank)| core[0] == 0 && rank != u64::MAX)
            && !self.source.trim().is_empty()
            && self.source.len() <= 128 * 1024
            && !self.source.contains('\0')
            && self.sha256 == sha(&self.source)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Package {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime: Option<Runtime>,
    pub manifest: Manifest,
    pub code: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upstream: Option<super::compat::Proof>,
}

pub(super) fn sha(data: impl AsRef<[u8]>) -> String {
    format!("{:x}", Sha256::digest(data.as_ref()))
}

/// Numeric release components, then prerelease rank. A final version sorts
/// above every alpha of that same version, including alpha.4294967295.
pub(super) fn version(value: &str) -> Option<([u32; 3], u64)> {
    let parse = |s: &str| {
        if s.is_empty()
            || (s.starts_with('0') && s.len() != 1)
            || !s.bytes().all(|c| c.is_ascii_digit())
        {
            return None;
        }
        s.parse::<u32>().ok()
    };
    let (core, rank) = match value.split_once("-alpha.") {
        Some((base, n)) => (base, u64::from(parse(n)?)),
        None => (value, u64::MAX),
    };
    let mut fields = core.split('.');
    let result = [
        parse(fields.next()?)?,
        parse(fields.next()?)?,
        parse(fields.next()?)?,
    ];
    fields.next().is_none().then_some((result, rank))
}

#[cfg(test)]
#[test]
fn alpha_updates_are_ordered_by_release_then_numeric_iteration() {
    let versions = [
        "0.1.0-alpha.1",
        "0.1.0-alpha.9",
        "0.1.0-alpha.10",
        "0.1.0",
        "0.1.1-alpha.1",
        "1.0.0",
    ];
    assert!(
        versions
            .windows(2)
            .all(|p| version(p[0]).unwrap() < version(p[1]).unwrap())
    );
    for bad in [
        "0.1.0-alpha",
        "0.1.0-alpha.01",
        "0.1.0-alpha.4294967296",
        "0.1.0-alpha.1.1",
    ] {
        assert!(version(bad).is_none());
    }
}
pub(super) fn valid_name(name: &str) -> bool {
    (1..=48).contains(&name.len())
        && name.as_bytes()[0].is_ascii_lowercase()
        && name
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
}
pub(super) fn label(value: &str, limit: usize) -> bool {
    !value.trim().is_empty()
        && value.chars().count() <= limit
        && !value
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
}

impl Setting {
    fn accepts(&self, value: &Value) -> bool {
        match self.kind.as_str() {
            "text" => value.as_str().is_some_and(|s| s.len() <= 1024),
            "integer" => value.as_i64().is_some_and(|n| i32::try_from(n).is_ok()),
            "number" => value.as_f64().is_some_and(f64::is_finite),
            "strings" => value.as_array().is_some_and(|values| {
                values.len() <= 64
                    && values
                        .iter()
                        .all(|v| v.as_str().is_some_and(|s| s.len() <= 256))
            }),
            "boolean" => value.is_boolean(),
            _ => false,
        }
    }
}

impl Manifest {
    pub fn defaults(&self) -> Config {
        self.settings
            .iter()
            .map(|s| (s.key.clone(), s.default.clone()))
            .collect()
    }
    pub fn validate_config(&self, values: &Config) -> Result<(), HostError> {
        if self.settings.len() != values.len()
            || serde_json::to_vec(values)?.len() > 128 * 1024
            || !self
                .settings
                .iter()
                .all(|s| values.get(&s.key).is_some_and(|v| s.accepts(v)))
        {
            return Err(HostError::Bad("插件设置的字段、类型或长度不符合清单。"));
        }
        if self.format == "maibot.plugin.v2" {
            super::compat::validate_config(&self.id, values)?;
        }
        Ok(())
    }
    pub fn allows(&self, cap: &str) -> bool {
        self.capabilities.iter().any(|v| v == cap)
    }
    pub fn component(&self, kind: &str, name: &str) -> bool {
        self.find_component(kind, name).is_some()
    }
    pub fn find_component(&self, kind: &str, name: &str) -> Option<&Component> {
        self.components
            .iter()
            .find(|c| c.kind == kind && c.name == name)
    }
}

impl Package {
    pub fn example() -> Result<Self, HostError> {
        let package: Self = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/python/starlight.aionema-plugin"
        )))?;
        package.validate()?;
        Ok(package)
    }
    pub fn digest(&self) -> Result<String, HostError> {
        Ok(sha(serde_json::to_vec(self)?))
    }
    pub fn validate(&self) -> Result<(), HostError> {
        let m = &self.manifest;
        match (&self.upstream, &self.runtime) {
            (None, Some(worker)) if worker.valid() && serde_json::to_vec(m)?.len() <= 64 * 1024 => {
            }
            (Some(_), None) => {}
            _ => {
                return Err(HostError::Bad(
                    "插件包的运行模块缺失，或协议、版本、校验值不匹配。请用独立 SDK 重新打包。",
                ));
            }
        }
        if self.code.trim().is_empty() || self.code.len() > 128 * 1024 || self.code.contains('\0') {
            return Err(HostError::Bad(
                "请检查插件清单、组件、权限、配置和源文件。每个注入点都要声明同名权限。",
            ));
        }
        m.validate_declaration(self.upstream.is_some())
    }
}

impl Manifest {
    pub fn validate_declaration(&self, upstream: bool) -> Result<(), HostError> {
        let m = self;
        if !dependencies::valid(&m.dependencies) {
            return Err(dependencies::BAD_SPEC);
        }
        let mut components = BTreeSet::new();
        let mut keys = BTreeSet::new();
        let mut capabilities = BTreeSet::new();
        let valid = (m.format == "aionema.plugin.v1" && !upstream
            || m.format == "maibot.plugin.v2" && upstream)
            && (3..=80).contains(&m.id.len())
            && (m.id.as_bytes()[0].is_ascii_lowercase() || upstream)
            && m.id.bytes().all(|c| {
                c.is_ascii_lowercase()
                    || c.is_ascii_digit()
                    || matches!(c, b'.' | b'-' | b'_')
                    || upstream && c.is_ascii_uppercase()
            })
            && version(&m.version).is_some()
            && label(&m.name, 100)
            && label(&m.author, 100)
            && label(&m.license, 80)
            && label(&m.description, 1000)
            && m.tags.len() <= 8
            && m.tags.iter().all(|t| label(t, 40))
            && (1..=16).contains(&m.components.len())
            && m.components.iter().all(|c| {
                (!c.delivered_only || (upstream && c.kind == "delivery_recorded"))
                    && c.parameters.as_deref().is_none_or(|schema| {
                        !upstream
                            && c.kind == "tool"
                            && m.allows("planner_tool")
                            && ToolParameter::valid_schema(schema)
                    })
                    && c.argument_example.as_ref().is_none_or(|example| {
                        c.parameters
                            .as_deref()
                            .is_some_and(|schema| ToolParameter::valid_arguments(schema, example))
                    })
                    && (!candidate_filter(&c.kind) || !upstream)
                    && (if hook(&c.kind) {
                        (-100..=100).contains(&c.order.unwrap_or_default()) && m.allows(&c.kind)
                    } else if subscription(&c.kind) {
                        c.order.is_none() && m.allows(&c.kind)
                    } else {
                        c.order.unwrap_or_default() == 0
                            && matches!(c.kind.as_str(), "command" | "tool" | "event")
                    })
                    && valid_name(&c.name)
                    && label(&c.description, 200)
                    && components.insert((&c.kind, &c.name))
            })
            && m.settings.len() <= 16
            && m.settings.iter().all(|s| {
                valid_name(&s.key)
                    && keys.insert(&s.key)
                    && label(&s.label, 200)
                    && s.accepts(&s.default)
            })
            && m.capabilities.iter().all(|c| {
                (matches!(c.as_str(), "reply" | "storage" | "log")
                    || (matches!(
                        c.as_str(),
                        "llm.generate"
                            | "llm.get_available_models"
                            | "message.get_recent"
                            | "send.image"
                            | "send.emoji"
                    ) && m.components.iter().any(|entry| entry.kind == "command"))
                    || (c == "message.build_readable" && m.allows("message.get_recent"))
                    || (upstream
                        && matches!(
                            c.as_str(),
                            "message.get_by_id"
                                | "message.get_by_time_in_chat"
                                | "message.count_new"
                        )
                        && m.allows("message.get_recent"))
                    || (c == "planner_tool"
                        && m.components.iter().any(|entry| entry.parameters.is_some()))
                    || ((hook(c) || subscription(c))
                        && m.components.iter().any(|entry| &entry.kind == c)))
                    && capabilities.insert(c)
            });
        if !valid {
            return Err(HostError::Bad(
                "请检查插件清单、组件、权限、配置和源文件。每个注入点都要声明同名权限。",
            ));
        }
        m.validate_config(&m.defaults())
    }
}

#[cfg(test)]
#[test]
fn planner_tools_require_a_native_schema_and_matching_grant() {
    let mut package = Package::example().unwrap();
    let mut tool = json!({"kind":"tool", "name":"lookup", "description":"Look up a value."});
    package.manifest.components = vec![serde_json::from_value(tool.clone()).unwrap()];
    package.manifest.capabilities.clear();
    package.validate().unwrap();
    assert_eq!(
        serde_json::to_value(&package.manifest.components[0]).unwrap(),
        tool
    );
    tool["parameters"] = Value::Null;
    assert!(serde_json::from_value::<Component>(tool).is_err());

    package.manifest.capabilities.push("planner_tool".into());
    assert!(package.validate().is_err());
    package.manifest.components[0].parameters = Some(vec![]);
    package.validate().unwrap();
    package.manifest.capabilities.clear();
    assert!(package.validate().is_err());
    package.manifest.capabilities.push("planner_tool".into());
    package.manifest.components[0].argument_example = Some(json!({"extra":true}));
    assert!(package.validate().is_err());
    package.manifest.components[0].argument_example = None;
    package.manifest.components[0].kind = "command".into();
    assert!(package.validate().is_err());
    package.manifest.components[0].kind = "tool".into();
    let param = json!({"name":"key", "kind":"text", "description":"Key", "required":true});
    package.manifest.components[0].parameters =
        Some(serde_json::from_value(json!([param, param])).unwrap());
    assert!(package.validate().is_err());
    package.manifest.components[0].parameters =
        Some(serde_json::from_value(json!([param])).unwrap());
    package.validate().unwrap();

    package.runtime = None;
    package.manifest.format = "maibot.plugin.v2".into();
    package.upstream = Some(super::compat::Proof {
        development: None,
        contract: super::profiles::Contract::select(&json!({
            "host_application":{"min_version":"1.3.0","max_version":"1.4.99"},
            "sdk":{"min_version":"2.8.2","max_version":"2.24.0"}
        }))
        .unwrap(),
        repository: String::new(),
        original_sha256: String::new(),
        catalog_sha256: String::new(),
        modules: Default::default(),
        commit: String::new(),
        code_sha256: String::new(),
        manifest_sha256: String::new(),
        limitations: vec![],
    });
    assert!(package.validate().is_err());
}
