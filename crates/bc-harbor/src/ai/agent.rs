//! The minimal agent (PART 9): ties the LLM seam to the MCP seam. The agent takes a
//! fingerprint summary and asks the model which category to try first — the model
//! proposes, the policy disposes: whatever the agent suggests still passes the blast
//! ceiling, the scope and the gate before a single probe fires.

use crate::ai::{llm, mcp};
use crate::error::Result;

/// A proposing agent: holds a model reference and the tool surface, acts through
/// neither.
pub struct Agent<'a> {
    llm: &'a dyn llm::Llm,
}

impl<'a> Agent<'a> {
    /// An agent over one model.
    pub fn new(llm: &'a dyn llm::Llm) -> Self {
        Self { llm }
    }

    /// The tool list the model sees: the category surface from the MCP seam.
    pub fn tools(&self) -> Vec<mcp::Tool> {
        mcp::list_tools()
    }

    /// The proposal: asks the model which category suits the fingerprint summary and
    /// returns its answer verbatim. The scheduler still gates whatever comes back.
    pub fn suggest(&self, fingerprint: &str) -> Result<String> {
        let prompt = format!(
            "Categories: {}. Which category suits the asset described as {fingerprint:?}?",
            self.tools().iter().map(mcp::Tool::to_prompt_line).collect::<Vec<_>>().join("; ")
        );
        llm::complete(self.llm, &prompt)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_agent_proposes_through_the_model() {
        let agent = Agent::new(&crate::ai::llm::EchoLlm);
        assert_eq!(agent.tools().len(), crate::categories::all().len());
        let answer = agent.suggest("nginx on 127.0.0.1:8080, PHP-CGI").unwrap();
        assert!(answer.contains("nginx on 127.0.0.1:8080, PHP-CGI"));
        assert!(answer.contains("Categories:"));
    }
}