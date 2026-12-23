//! The limit on questions to the human. The briefs are written for a limit of
//! 5; another number is put into them when a prompt is built.

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};

use super::owner::{Answer, Importance};
use crate::variant::control;
use crate::variant::rsdd::{MAX_QUESTIONS, REVIEWER_BRIEF};

/// Every sentence of a brief that names the limit.
pub const SENTENCES: &[(&str, &[&str])] = &[
    (
        control::BRIEF,
        &[
            "At most 5 questions, most important first.",
            "Keep the top 5 at most.",
        ],
    ),
    (
        REVIEWER_BRIEF,
        &[
            "At most 5 questions, most important first.",
            "The limit of 5 is not a target.",
            "ask them until you reach 5 before dropping any.",
            "Ask up to 5, following the question limit.",
        ],
    ),
];

/// Questions the hybrid variant may ask before the code is written.
pub const HYBRID_BEFORE: usize = 3;

pub const INTERVIEW: &str = "\nThe human will answer at most {{LIMIT}} questions in total. Everything you want an answer to counts: a message that asks three things uses three questions, and a request to confirm something, such as a summary or a plan, counts as a question too. Choose what to ask accordingly.\n";
pub const USED_UP: &str = "The limit of {{LIMIT}} questions is used up, and the human will not answer any more. What you asked and got no answer to stays unanswered.\n\n";
/// In place of the human's answer to a question beyond the limit.
pub const NO_ANSWER: &str =
    "The limit of questions is used up. This choice is up to the implementer.";
pub const REVIEWER_NOTE: &str = "\n\n## Earlier answers\n\nThe task file also contains questions about this task that the human has already answered; these answers count as settled.\n";

/// A question that did not reach the human.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Unanswered {
    pub session: String,
    pub asked: String,
}

/// The brief with `limit` in place of 5. Fails if a sentence that names the
/// limit is not there exactly once.
pub fn brief(name: &str, text: &str, limit: usize) -> Result<String> {
    let Some((_, sentences)) = SENTENCES.iter().find(|(brief, _)| *brief == name) else {
        return Ok(text.to_string());
    };
    let mut text = text.to_string();
    for sentence in *sentences {
        if text.matches(sentence).count() != 1 {
            bail!("{name} does not have the sentence `{sentence}` exactly once");
        }
        let mut changed = sentence.replace(&MAX_QUESTIONS.to_string(), &limit.to_string());
        if limit == 1 {
            changed = changed.replace("1 questions", "1 question");
        }
        text = text.replace(sentence, &changed);
    }
    Ok(text)
}

pub fn no_answer(number: usize, asked: &str) -> Answer {
    Answer {
        question: number,
        asked: asked.to_string(),
        answer: NO_ANSWER.to_string(),
        choice: Some("implementer".to_string()),
        importance: Importance::Uncovered,
        revealed: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_limit_changes_and_a_missing_sentence_is_an_error() {
        for (name, sentences) in SENTENCES {
            let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("..")
                .join(name);
            let text = std::fs::read_to_string(path).unwrap();
            assert_eq!(brief(name, &text, MAX_QUESTIONS).unwrap(), text);
            let two = brief(name, &text, 2).unwrap();
            assert!(two.contains("At most 2 questions, most important first."));
            let changed = text.lines().zip(two.lines()).filter(|(a, b)| a != b);
            assert_eq!(changed.count(), sentences.len());
            assert!(
                brief(name, &text, 1)
                    .unwrap()
                    .contains("At most 1 question,")
            );
            let broken = text.replace(sentences[1], "");
            assert!(brief(name, &broken, 2).is_err());
        }
    }
}
