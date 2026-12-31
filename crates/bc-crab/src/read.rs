//! What a reply means: one pass for everything it says on its own (what it is about, the
//! use, speed or quality, yes or no, smaller or bigger); for the computers, one more for
//! what is being asked and one for each computer. Numbers are read by the app's code.

use std::path::Path;

use anyhow::Result;
use serde::Serialize;

use crate::link::{ambiguous, link, mark, Computer};
use crate::model::Model;

/// What was just asked, in the words the model learned: "" for nothing, "use", "priority",
/// "computers" or "confirm".
pub fn question(asked: &str) -> &'static str {
    match asked {
        "use" => "What do you want the model to do?",
        "priority" => "Should answers come quickly, or be as good as possible?",
        "computers" => COMPUTERS,
        "confirm" | "nav" => "Shall I apply this?",
        _ => "What can I help with?",
    }
}
pub const COMPUTERS: &str = "Which computers may I use?";

/// Below these the model is asked nothing of: the person is asked again.
pub const SURE_TEXT: f32 = 0.7;
pub const SURE_COMPUTERS: f32 = 0.9;

#[derive(Debug, Clone, Serialize)]
pub struct Said {
    pub label: String,
    pub confidence: f32,
    pub sure: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Choice {
    /// "choice", "all", "delegate", "question", "off_topic" or "clarify".
    pub intent: String,
    /// Indexes of the computers to use, for a choice or all.
    pub used: Vec<usize>,
    pub confidence: f32,
    pub sure: bool,
    /// Whether any phrase of the reply meant a computer.
    pub mentioned: bool,
}

/// Everything a reply says apart from which computers it means.
#[derive(Debug, Clone, Serialize)]
pub struct Understood {
    /// "need", "setup", "why", "models", "run", "about", "greet", "thanks", "reset" or
    /// "off_topic".
    pub topic: Said,
    /// "chat", "code", "writing", "reasoning", "docs", "any" (you pick) or "none" (not said).
    pub r#use: Said,
    /// "fast", "quality", "balanced", "many", "any" or "none".
    pub priority: Said,
    /// "yes", "no" or "none".
    pub confirm: Said,
    /// "smaller", "bigger" or "none".
    pub size: Said,
}

pub struct Reader(Model);

impl Reader {
    pub fn load(dir: &Path) -> Result<Self> {
        Model::load(dir).map(Self)
    }

    pub fn understand(&mut self, asked: &str, reply: &str) -> Result<Understood> {
        let scores = self.0.scores(question(asked), reply)?;
        let said = |head| -> Result<Said> {
            let (label, confidence) = self.0.best(&scores, head)?;
            Ok(Said { label, confidence, sure: confidence >= SURE_TEXT })
        };
        Ok(Understood { topic: said("topic")?, r#use: said("use")?, priority: said("priority")?, confirm: said("confirm")?, size: said("size")? })
    }

    pub fn computers(&mut self, reply: &str, computers: &[Computer]) -> Result<Choice> {
        let spans = link(reply, computers);
        let (mut intent, mut confidence) = self.0.pick("intent", COMPUTERS, &mark(reply, &spans, None))?;
        let mut labels = Vec::new();
        let mut lowest = confidence;
        for (i, c) in computers.iter().enumerate() {
            let target = format!("target {} {}{}{}", c.kind, c.os, if c.gpu { " gpu" } else { "" }, if c.this { " this computer" } else { "" });
            let (label, sure) = self.0.pick("pc", &target, &mark(reply, &spans, Some(i)))?;
            lowest = lowest.min(sure);
            labels.push(label);
        }
        if intent == "choice" || intent == "all" {
            confidence = lowest;
        }
        if ambiguous(&spans) {
            intent = "clarify".into();
        }
        let (intent, used) = outcome(intent, &labels);
        Ok(Choice { sure: confidence >= SURE_COMPUTERS, intent, used, confidence, mentioned: !spans.is_empty() })
    }
}

/// What to do with the intent and what was said of each computer.
fn outcome(intent: String, labels: &[String]) -> (String, Vec<usize>) {
    if intent != "choice" && intent != "all" {
        return (intent, Vec::new());
    }
    if intent == "choice" && labels.iter().all(|l| l == "not_mentioned") {
        return ("clarify".into(), Vec::new());
    }
    let with = |wanted: &dyn Fn(&str) -> bool| labels.iter().enumerate().filter(|(_, l)| wanted(l)).map(|(i, _)| i).collect::<Vec<_>>();
    let allowed = with(&|l| l == "allowed");
    let used = if !allowed.is_empty() && intent != "all" { allowed } else { with(&|l| l != "excluded") };
    if used.is_empty() {
        ("clarify".into(), used)
    } else {
        ("choice".into(), used)
    }
}
