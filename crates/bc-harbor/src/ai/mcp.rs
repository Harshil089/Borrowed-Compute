//! The MCP seam (PART 9): the category matrix exposed to a model as tools. The list
//! is the stable set from `categories::Category::all`; calling a tool returns the
//! category's description — enough context for a proposal, no more. The model sees
//! names and descriptions; it never triggers a probe from here — the scheduler gates
//! that.

use crate::categories;
use crate::error::{Error, Result};

/// One tool in the surface: the category slug and its description.
#[derive(Debug, Clone)]
pub struct Tool {
    /// The category slug; the tool's name.
    pub name: String,
    /// The category description; the tool's description.
    pub description: String,
}

impl Tool {
    /// Renders the tool as one MCP-style line for a prompt.
    pub fn to_prompt_line(&self) -> String {
        format!("{} — {}", self.name, self.description)
    }
}

/// Lists the tools: one per category, in registry order.
pub fn list_tools() -> Vec<Tool> {
    categories::all()
        .iter()
        .map(|c| Tool { name: c.slug().to_string(), description: c.description().to_string() })
        .collect()
}

/// Calls one tool: the category description for the named slug. An unknown tool
/// errors — a typo from the model is a gap, not a quiet.
pub fn call_tool(name: &str) -> Result<String> {
    categories::all()
        .iter()
        .find(|c| c.slug() == name)
        .map(|c| c.description().to_string())
        .ok_or_else(|| Error::data("mcp", format!("unknown tool {name}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_surface_is_one_tool_per_category() {
        let tools = list_tools();
        assert_eq!(tools.len(), categories::all().len());
        // One tool per category, no duplicates.
        let mut seen = std::collections::HashSet::new();
        for tool in &tools {
            assert!(seen.insert(tool.name.clone()), "duplicate tool {}", tool.name);
            assert!(tool.description.contains(' '));
        }
        assert!(list_tools().iter().any(|t| t.name == "sqli"));
    }

    #[test]
    fn calling_a_tool_returns_the_description() {
        let desc = call_tool("sqli").unwrap();
        assert!(!desc.is_empty());
        assert!(call_tool("nope").is_err());
    }
}