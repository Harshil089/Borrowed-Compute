//! Running the classifier: a question and a reply go in as a pair, and a score for each
//! label of every head comes out of the one pass. One pair a call, since batching changes what a quantized model says.

use std::path::Path;

use anyhow::{anyhow, Context, Result};
use ort::session::Session;
use ort::value::Tensor;
use tokenizers::Tokenizer;

/// The most tokens of a pair the model was trained on.
const MAX_TOKENS: usize = 96;

pub struct Model {
    tokenizer: Tokenizer,
    session: Session,
    /// `head:label`, in the order the model scores them.
    labels: Vec<String>,
}

impl Model {
    pub fn load(dir: &Path) -> Result<Self> {
        let mut tokenizer = Tokenizer::from_file(dir.join("tokenizer.json")).map_err(|e| anyhow!("{e}"))?;
        tokenizer.with_truncation(Some(tokenizers::TruncationParams { max_length: MAX_TOKENS, ..Default::default() })).map_err(|e| anyhow!("{e}"))?;
        tokenizer.with_padding(None);
        let labels: serde_json::Value = serde_json::from_slice(&std::fs::read(dir.join("labels.json"))?)?;
        let labels = serde_json::from_value(labels["labels"].clone()).context("labels.json lists no labels")?;
        let session = Session::builder()?.with_intra_threads(2).map_err(|e| anyhow!("{e}"))?.commit_from_file(dir.join("model.onnx"))?;
        Ok(Self { tokenizer, session, labels })
    }

    /// The likeliest of one head's labels for the pair, and how sure the model is of it.
    pub fn pick(&mut self, head: &str, first: &str, second: &str) -> Result<(String, f32)> {
        let scores = self.scores(first, second)?;
        self.best(&scores, head)
    }

    pub fn best(&self, scores: &[f32], head: &str) -> Result<(String, f32)> {
        best(&self.labels, scores, head)
    }

    /// Every head's scores for the pair, for `best` to choose from.
    pub fn scores(&mut self, first: &str, second: &str) -> Result<Vec<f32>> {
        let encoded = self.tokenizer.encode((first, second), true).map_err(|e| anyhow!("{e}"))?;
        let length = encoded.get_ids().len();
        let tensor = |v: &[u32]| Tensor::from_array(([1, length], v.iter().map(|&x| i64::from(x)).collect::<Vec<_>>()));
        let out = self.session.run(ort::inputs![
            "input_ids" => tensor(encoded.get_ids())?,
            "attention_mask" => tensor(encoded.get_attention_mask())?,
            "token_type_ids" => tensor(encoded.get_type_ids())?,
        ])?;
        let (_, scores) = out["logits"].try_extract_tensor::<f32>()?;
        Ok(scores.to_vec())
    }
}

/// The highest scoring label of one question, and its share of that question's scores.
fn best(labels: &[String], scores: &[f32], question: &str) -> Result<(String, f32)> {
    let prefix = format!("{question}:");
    let own: Vec<(&str, f32)> = labels.iter().zip(scores).filter_map(|(l, &s)| Some((l.strip_prefix(&prefix)?, s))).collect();
    let &(label, top) = own.iter().max_by(|a, b| a.1.total_cmp(&b.1)).with_context(|| format!("the model has no labels for {question}"))?;
    let sum: f32 = own.iter().map(|(_, s)| (s - top).exp()).sum();
    Ok((label.to_string(), 1.0 / sum))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_among_one_questions_labels() {
        let labels: Vec<String> = ["use:chat", "use:code", "priority:fast"].iter().map(|s| s.to_string()).collect();
        let (label, sure) = best(&labels, &[1.0, 1.0 + 3f32.ln(), 9.0], "use").unwrap();
        assert_eq!(label, "code");
        assert!((sure - 0.75).abs() < 1e-5);
        assert!(best(&labels, &[1.0, 1.0, 1.0], "computers").is_err());
    }
}
