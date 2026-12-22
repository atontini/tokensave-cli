//! Human-facing catalog and invocation of tools from the shared MCP registry.

use std::collections::BTreeSet;
use std::path::PathBuf;

use serde::Serialize;
use serde_json::Value;

use crate::config::{self, Toolset};
use crate::errors::{Result, TokenSaveError};
use crate::mcp::tools::{
    get_listed_tool_definitions, handle_tool_call, is_read_only_tool, partition_tool_areas,
    ToolDefinition, MORE_TOOL,
};
use crate::tokensave::TokenSave;

const GRAPH_SELECTORS: [&str; 2] = ["graph_root", "graph_branch"];
#[cfg(feature = "tui")]
const MAX_DISPLAY_BYTES: usize = 64 * 1024;

pub(crate) struct Catalog {
    root: PathBuf,
    tools: Vec<ToolDefinition>,
}

#[derive(Serialize)]
struct ToolSummary<'a> {
    name: &'a str,
    description: &'a str,
    read_only: bool,
}

pub(crate) fn collect(project: Option<String>, all: bool) -> Result<Catalog> {
    let root = config::resolve_path_with_discovery(project);
    let toolset = Toolset::resolve(config::load_config(&root)?.tools.unwrap_or_default());
    let (disabled, _) = partition_tool_areas(&crate::user_config::disabled_tool_areas_setting());
    let revealed = if all {
        BTreeSet::from(["all".to_owned()])
    } else {
        BTreeSet::new()
    };
    let mut tools = get_listed_tool_definitions(toolset, &revealed, &disabled);
    tools.retain(|tool| tool.name != MORE_TOOL);
    tools.sort_unstable_by(|left, right| left.name.cmp(&right.name));
    Ok(Catalog { root, tools })
}

fn fail(message: impl Into<String>) -> TokenSaveError {
    TokenSaveError::Config {
        message: message.into(),
    }
}

fn validate_arguments(tool: &ToolDefinition, args: &Value) -> Result<()> {
    let arguments = args
        .as_object()
        .ok_or_else(|| fail("Tool arguments must be a JSON object."))?;
    if arguments
        .keys()
        .any(|key| GRAPH_SELECTORS.contains(&key.as_str()))
    {
        return Err(fail(
            "Use --project to choose the graph for the Tool Catalog.",
        ));
    }
    if let Some(required) = tool.input_schema.get("required").and_then(Value::as_array) {
        for key in required.iter().filter_map(Value::as_str) {
            if !arguments.contains_key(key) {
                return Err(fail(format!("Missing required parameter: {key}")));
            }
        }
    }
    if let Some(properties) = tool
        .input_schema
        .get("properties")
        .and_then(Value::as_object)
    {
        for (name, value) in arguments {
            let Some(schema) = properties.get(name) else {
                if tool.input_schema.get("additionalProperties") == Some(&Value::Bool(false)) {
                    return Err(fail(format!("Unknown parameter: {name}")));
                }
                continue;
            };
            if let Some(kind) = schema.get("type").and_then(Value::as_str) {
                let valid = match kind {
                    "string" => value.is_string(),
                    "boolean" => value.is_boolean(),
                    "integer" => value.is_i64() || value.is_u64(),
                    "number" => value.is_number(),
                    "array" => value.is_array(),
                    "object" => value.is_object(),
                    "null" => value.is_null(),
                    _ => true,
                };
                if !valid {
                    return Err(fail(format!("Parameter {name} requires a JSON {kind}.")));
                }
            }
            if schema
                .get("enum")
                .and_then(Value::as_array)
                .is_some_and(|options| !options.contains(value))
            {
                return Err(fail(format!(
                    "Parameter {name} must match one of the values in its schema."
                )));
            }
        }
    }
    Ok(())
}

impl Catalog {
    fn find(&self, name: &str) -> Result<&ToolDefinition> {
        self.tools
            .iter()
            .find(|tool| tool.name == name)
            .ok_or_else(|| fail(format!("Tool is not visible in this catalog: {name}")))
    }

    async fn invoke(&self, tool: &ToolDefinition, args: Value, confirmed: bool) -> Result<Value> {
        validate_arguments(tool, &args)?;
        let read_only = is_read_only_tool(tool);
        if !read_only && !confirmed {
            return Err(fail(
                "This tool may write. Review its arguments and pass --yes to run it.",
            ));
        }
        // Keep the project's normal graph selection while avoiding automatic initialization.
        let read_graph = TokenSave::open_read_only(&self.root, None).await?;
        let graph = if read_only {
            read_graph
        } else {
            drop(read_graph);
            TokenSave::open(&self.root).await?
        };
        Ok(handle_tool_call(&graph, &tool.name, args, None, None)
            .await?
            .value)
    }
}

/// Print a finite catalog, one schema, or the result of an explicit tool invocation.
pub async fn write_snapshot(
    project: Option<String>,
    all: bool,
    name: Option<&str>,
    args: Option<&str>,
    yes: bool,
) -> Result<()> {
    let catalog = collect(project, all)?;
    let payload = if let Some(name) = name {
        let tool = catalog.find(name)?;
        if let Some(args) = args {
            catalog
                .invoke(tool, serde_json::from_str(args)?, yes)
                .await?
        } else {
            serde_json::json!({"definition": tool, "read_only": is_read_only_tool(tool)})
        }
    } else {
        let tools: Vec<_> = catalog
            .tools
            .iter()
            .map(|tool| ToolSummary {
                name: &tool.name,
                description: tool.description.lines().next().unwrap_or_default(),
                read_only: is_read_only_tool(tool),
            })
            .collect();
        serde_json::json!({"project": catalog.root, "tools": tools})
    };
    let tool_error = payload.get("isError").and_then(Value::as_bool) == Some(true);
    println!("{}", serde_json::to_string_pretty(&payload)?);
    if tool_error {
        return Err(fail("The tool returned an error."));
    }
    Ok(())
}

#[cfg(feature = "tui")]
impl Catalog {
    pub(crate) fn view(&self) -> tokensave_tui::ToolCatalog {
        use tokensave_tui::{ToolEntry, ToolField};
        let tools = self
            .tools
            .iter()
            .map(|tool| {
                let required = tool.input_schema.get("required").and_then(Value::as_array);
                let fields = tool
                    .input_schema
                    .get("properties")
                    .and_then(Value::as_object)
                    .into_iter()
                    .flatten()
                    .filter(|(name, _)| !GRAPH_SELECTORS.contains(&name.as_str()))
                    .map(|(name, field)| ToolField {
                        name: name.clone(),
                        kind: field
                            .get("type")
                            .and_then(Value::as_str)
                            .unwrap_or("JSON")
                            .to_owned(),
                        description: field_hint(field),
                        required: required.is_some_and(|required| {
                            required.iter().any(|key| key.as_str() == Some(name))
                        }),
                    })
                    .collect();
                ToolEntry {
                    name: tool.name.clone(),
                    description: tool.description.clone(),
                    read_only: is_read_only_tool(tool),
                    fields,
                }
            })
            .collect();
        tokensave_tui::ToolCatalog {
            project: self.root.display().to_string(),
            tools,
        }
    }

    fn form_arguments(&self, name: &str, values: &[(String, String)]) -> Result<Value> {
        let tool = self.find(name)?;
        let mut arguments = serde_json::Map::new();
        for (name, value) in values {
            let Some(schema) = tool
                .input_schema
                .get("properties")
                .and_then(|props| props.get(name))
            else {
                return Err(fail(format!("Unknown parameter: {name}")));
            };
            let value = if schema.get("type").and_then(Value::as_str) == Some("string") {
                Value::String(value.clone())
            } else {
                serde_json::from_str(value)
                    .map_err(|error| fail(format!("Invalid JSON for {name}: {error}")))?
            };
            arguments.insert(name.clone(), value);
        }
        let args = Value::Object(arguments);
        validate_arguments(tool, &args)?;
        Ok(args)
    }

    /// Check form values and return the parsed arguments for review.
    pub(crate) fn preview_form(&self, name: &str, values: &[(String, String)]) -> Result<String> {
        Ok(serde_json::to_string_pretty(
            &self.form_arguments(name, values)?,
        )?)
    }

    pub(crate) async fn invoke_form(
        &self,
        name: &str,
        values: &[(String, String)],
        confirmed: bool,
    ) -> Result<tokensave_tui::ToolOutput> {
        let tool = self.find(name)?;
        let args = self.form_arguments(name, values)?;
        let payload = self.invoke(tool, args, confirmed).await?;
        let is_error = payload.get("isError").and_then(Value::as_bool) == Some(true);
        let mut json = serde_json::to_string_pretty(&payload)?;
        let truncated = json.len() > MAX_DISPLAY_BYTES;
        if truncated {
            json.truncate(crate::text::utf8_prefix_at_or_before(&json, MAX_DISPLAY_BYTES).len());
        }
        Ok(tokensave_tui::ToolOutput {
            is_error,
            truncated,
            json,
        })
    }
}

#[cfg(feature = "tui")]
fn field_hint(field: &Value) -> String {
    let mut hints = Vec::new();
    if let Some(description) = field.get("description").and_then(Value::as_str) {
        hints.push(description.to_owned());
    }
    if let Some(options) = field.get("enum").and_then(Value::as_array) {
        let options: Vec<_> = options.iter().map(Value::to_string).collect();
        hints.push(format!("Options: {}.", options.join(", ")));
    }
    if let Some(default) = field.get("default") {
        hints.push(format!("Default: {default}."));
    }
    hints.join(" ")
}

#[cfg(all(test, feature = "tui"))]
mod tests {
    use super::*;

    #[test]
    fn form_preview_rejects_malformed_values_and_shows_parsed_arguments() -> Result<()> {
        let catalog = Catalog {
            root: PathBuf::new(),
            tools: vec![serde_json::from_value(serde_json::json!({
                "name": "fixture",
                "description": "",
                "inputSchema": {"type": "object", "properties": {
                    "mode": {"type": "string", "enum": ["fast", "safe"]},
                    "paths": {"type": "array"}
                }}
            }))?],
        };
        let preview = |name: &str, value: &str| {
            catalog.preview_form("fixture", &[(name.to_owned(), value.to_owned())])
        };
        assert!(preview("paths", "[1,").is_err());
        assert!(preview("paths", "{}").is_err());
        assert!(preview("mode", "other").is_err());
        assert_eq!(
            serde_json::from_str::<Value>(&preview("paths", r#"["a.rs"]"#)?)?,
            serde_json::json!({"paths": ["a.rs"]})
        );
        assert!(preview("mode", "safe")?.contains("\"safe\""));
        Ok(())
    }
}
