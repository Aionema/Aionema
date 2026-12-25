//! Native planner-tool contract. Only the schema and a single validated
//! result cross the provider boundary. Arguments and results are transient.
use super::*;
use serde_json::Value;
use std::collections::BTreeSet;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolParameter {
    pub name: String,
    pub kind: String,
    pub description: String,
    pub required: bool,
}

fn name(s: &str) -> bool {
    (1..=48).contains(&s.len())
        && s.as_bytes()[0].is_ascii_lowercase()
        && s.bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
}

impl ToolParameter {
    pub fn valid_schema(schema: &[Self]) -> bool {
        let mut names = BTreeSet::new();
        schema.len() <= 12
            && schema.iter().all(|p| {
                name(&p.name)
                    && names.insert(&p.name)
                    && matches!(p.kind.as_str(), "text" | "integer" | "boolean" | "number")
                    && !p.description.trim().is_empty()
                    && p.description.len() <= 200
                    && !p
                        .description
                        .chars()
                        .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
            })
    }

    pub fn valid_arguments(schema: &[Self], args: &Value) -> bool {
        let Some(fields) = args.as_object() else {
            return false;
        };
        Self::valid_schema(schema)
            && fields.len() <= schema.len()
            && fields.keys().all(|k| schema.iter().any(|p| &p.name == k))
            && schema.iter().all(|p| match fields.get(&p.name) {
                None => !p.required,
                Some(v) => match p.kind.as_str() {
                    "text" => v.as_str().is_some_and(|s| s.len() <= 1024),
                    "integer" => v.as_i64().is_some(),
                    "boolean" => v.is_boolean(),
                    "number" => {
                        v.as_i64().is_some() || v.is_f64() && v.as_f64().is_some_and(f64::is_finite)
                    }
                    _ => false,
                },
            })
            && serde_json::to_vec(args).is_ok_and(|bytes| bytes.len() <= 4096)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannerTool {
    pub plugin: String,
    pub name: String,
    pub description: String,
    pub parameters: Vec<ToolParameter>,
}

impl PlannerTool {
    pub fn valid(&self) -> bool {
        (3..=80).contains(&self.plugin.len())
            && self.plugin.as_bytes()[0].is_ascii_lowercase()
            && self.plugin.bytes().all(|c| {
                c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'.' | b'_' | b'-')
            })
            && name(&self.name)
            && !self.description.trim().is_empty()
            && self.description.chars().count() <= 200
            && ToolParameter::valid_schema(&self.parameters)
    }
}

/// A model chooses a one-based position, never a package, source or host path.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolRequest {
    pub tool: usize,
    pub arguments: Value,
}

impl ToolRequest {
    pub(crate) fn invalid() -> Self {
        Self {
            tool: 0,
            arguments: Value::Null,
        }
    }

    /// A zero selector never dispatches a tool. Keep only the local
    /// validation category alongside the metered, unusable writer output.
    pub(crate) fn rejected_reply(reason: ToolStatus) -> Self {
        Self {
            tool: 0,
            arguments: serde_json::json!(reason),
        }
    }

    pub(crate) fn reply_error(&self) -> Option<ToolStatus> {
        if self.tool != 0 {
            return None;
        }
        match serde_json::from_value(self.arguments.clone()).ok()? {
            reason @ (ToolStatus::ReplyJson
            | ToolStatus::ReplyFields
            | ToolStatus::ReplyEmpty
            | ToolStatus::ReplyLength) => Some(reason),
            _ => None,
        }
    }

    pub fn resolve<'a>(&self, offered: &'a [PlannerTool]) -> Option<&'a PlannerTool> {
        let target = offered.get(self.tool.checked_sub(1)?)?;
        (target.valid() && ToolParameter::valid_arguments(&target.parameters, &self.arguments))
            .then_some(target)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolResult {
    pub scope: Scope,
    pub plugin: String,
    pub name: String,
    pub arguments: Value,
    pub text: String,
}

/// Source references required to authorize a storage-derived answer.
pub struct ToolEvidence {
    pub plugin: String,
    pub name: String,
    pub sources: Vec<String>,
    pub history: Vec<LineRef>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolStatus {
    Invalid,
    ReplyJson,
    ReplyFields,
    ReplyEmpty,
    ReplyLength,
    Failed,
    Budget,
    /// A planner requested another step after spending its last round.
    PlanningRoundLimit,
    Stale,
    Requested,
    Repeated,
    Completed,
    Unavailable,
}
