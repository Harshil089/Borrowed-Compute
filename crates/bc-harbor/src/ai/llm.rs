//! The LLM seam (PART 9): the slot a language model would occupy. The crate bundles
//! no weights; the seam records what the harness expects of a model — one completion
//! per prompt — and refuses the degenerate calls (an empty prompt) before they reach
//! one.

use crate::error::{Error, Result};

/// One completion per prompt. Implementations are expected to be deterministic for
/// the harness's determinism gate; a real model must therefore be driven at a fixed
/// seed, or the gate will not hold.
pub trait Llm {
    /// Completes `prompt` in one shot.
    fn complete(&self, prompt: &str) -> Result<String>;
}

/// The echo model for tests and determinism runs: answers with the prompt verbatim.
#[derive(Debug, Default, Clone, Copy)]
pub struct EchoLlm;

impl Llm for EchoLlm {
    fn complete(&self, prompt: &str) -> Result<String> {
        Ok(prompt.to_string())
    }
}

/// Completes `prompt` through `llm`, refusing the degenerate calls first: an empty
/// prompt is an operator bug, not a model question.
pub fn complete(llm: &dyn Llm, prompt: &str) -> Result<String> {
    if prompt.trim().is_empty() {
        return Err(Error::data("llm", "empty prompt"));
    }
    llm.complete(prompt)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn echo_answers_verbatim() {
        let out = complete(&EchoLlm, "which category first?").unwrap();
        assert_eq!(out, "which category first?");
    }

    #[test]
    fn empty_prompts_are_refused() {
        assert!(complete(&EchoLlm, "").is_err());
        assert!(complete(&EchoLlm, "   \n").is_err());
    }
}