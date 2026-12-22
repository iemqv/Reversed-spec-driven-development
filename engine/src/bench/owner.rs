//! The simulated owner's structured answers and how they reach the asker.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::analysis::parse_json;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Importance {
    Important,
    Unimportant,
    Uncovered,
    /// Only asked to confirm a summary; not counted as a question.
    Confirmation,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Extent {
    Full,
    Partial,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reveal {
    pub id: String,
    pub extent: Extent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answer {
    pub question: usize,
    pub asked: String,
    pub answer: String,
    pub choice: Option<String>,
    pub importance: Importance,
    pub revealed: Vec<Reveal>,
}

#[derive(Deserialize)]
struct Answers {
    answers: Vec<Answer>,
}

/// One numbered question. The options are the labels with their text.
#[derive(Debug, Clone)]
pub struct Question {
    pub title: String,
    pub body: String,
    pub options: Vec<(String, String)>,
}

impl Question {
    pub fn new(title: &str, body: &str) -> Question {
        let mut options = Vec::new();
        let mut inside = false;
        for line in body.lines() {
            let line = line.trim();
            if line.starts_with("- **Options:**") {
                inside = true;
            } else if inside
                && let Some((label, text)) =
                    line.strip_prefix("- **").and_then(|r| r.split_once(":**"))
            {
                options.push((label.to_string(), text.trim().to_string()));
            }
        }
        Question {
            title: title.to_string(),
            body: body.trim().to_string(),
            options,
        }
    }
}

pub fn render_questions(questions: &[Question]) -> String {
    questions
        .iter()
        .enumerate()
        .map(|(i, q)| format!("### {}. {}\n{}\n", i + 1, q.title, q.body))
        .collect::<Vec<_>>()
        .join("\n")
}

/// `questions` is `None` for an interview message.
pub fn parse(
    output: &str,
    questions: Option<&[Question]>,
    known: &BTreeSet<String>,
) -> Result<Vec<Answer>, Vec<String>> {
    let answers = parse_json(output)
        .and_then(|v| {
            serde_json::from_value::<Answers>(v)
                .map_err(|e| format!("the JSON does not have the required form: {e}"))
        })
        .map_err(|e| vec![e])?
        .answers;
    let mut problems = Vec::new();
    let numbers: Vec<usize> = answers.iter().map(|a| a.question).collect();
    let expected: Vec<usize> = (1..=questions.map_or(answers.len(), <[_]>::len)).collect();
    if numbers != expected {
        problems.push(format!(
            "the entries are numbered {numbers:?}; they must be {expected:?}"
        ));
    }
    for answer in &answers {
        let mut problem =
            |text: String| problems.push(format!("entry {}: {text}", answer.question));
        if answer.answer.trim().is_empty() {
            problem("`answer` is empty".to_string());
        }
        for reveal in &answer.revealed {
            if !known.contains(&reveal.id) {
                problem(format!(
                    "`{}` is not a requirement of the intent",
                    reveal.id
                ));
            }
        }
        let reveals = !answer.revealed.is_empty();
        match answer.importance {
            Importance::Important if !reveals => {
                problem("is `important` but `revealed` is empty".to_string())
            }
            Importance::Unimportant | Importance::Uncovered if reveals => {
                problem("reveals a requirement, so it must be `important`".to_string())
            }
            _ => {}
        }
        if reveals && answer.choice.as_deref() == Some("implementer") {
            problem("reveals a requirement, so the choice is not `implementer`".to_string());
        }
        let options = questions
            .and_then(|q| q.get(answer.question.wrapping_sub(1)))
            .map(|q| q.options.as_slice())
            .unwrap_or_default();
        if !options.is_empty() {
            let mut labels: Vec<&str> = options.iter().map(|(label, _)| label.as_str()).collect();
            labels.extend(["other", "implementer"]);
            if !answer
                .choice
                .as_deref()
                .is_some_and(|c| labels.contains(&c))
            {
                problem(format!("`choice` must be one of {}", labels.join(", ")));
            }
        }
    }
    if problems.is_empty() {
        Ok(answers)
    } else {
        Err(problems)
    }
}

pub fn send_back(problems: &[String]) -> String {
    let mut text = String::from("Your output breaks the required format:\n\n");
    for problem in problems {
        text.push_str(&format!("- {problem}\n"));
    }
    text.push_str("\nReturn the whole JSON again, corrected.\n");
    text
}

/// The answer as the implementer gets it: the chosen option, if one fits as it
/// is, and the owner's words.
pub fn answer_text(question: &Question, answer: &Answer) -> String {
    let chosen = question
        .options
        .iter()
        .find(|(label, _)| Some(label) == answer.choice.as_ref());
    match chosen {
        Some((label, text)) => format!("{label}: {text}\n{}", answer.answer.trim()),
        None => answer.answer.trim().to_string(),
    }
}

/// The mark of SKILL.md, step 5.
pub fn mark(answer: &Answer) -> &'static str {
    match answer.choice.as_deref() {
        Some("Keep") => "keep",
        Some("implementer") => "agent's choice",
        _ => "change",
    }
}

/// The reply to an interview message.
pub fn reply(answers: &[Answer]) -> String {
    if let [only] = answers {
        return only.answer.trim().to_string();
    }
    answers
        .iter()
        .map(|a| format!("> {}\n\n{}", a.asked.trim(), a.answer.trim()))
        .collect::<Vec<_>>()
        .join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    const BODY: &str =
        "- **Now:** x (`a.py:1`)\n- **Options:**\n  - **Keep:** as is — k\n  - **A:** other — a\n";

    fn check(json: &str, list: bool) -> Result<Vec<Answer>, Vec<String>> {
        let questions = [Question::new("T", BODY)];
        let known = BTreeSet::from(["R1".to_string()]);
        parse(json, list.then_some(&questions[..]), &known)
    }

    fn entry(choice: &str, importance: &str, revealed: &str) -> String {
        format!(
            r#"{{"answers":[{{"question":1,"asked":"q","answer":"a","choice":{choice},"importance":"{importance}","revealed":[{revealed}]}}]}}"#
        )
    }

    #[test]
    fn answers_must_be_consistent() {
        let r1 = r#"{"id":"R1","extent":"full"}"#;
        assert!(check(&entry("\"A\"", "important", r1), true).is_ok());
        assert!(check(&entry("null", "important", r1), false).is_ok());
        assert!(check(r#"{"answers":[]}"#, false).unwrap().is_empty());
        assert!(check(r#"{"answers":[]}"#, true).is_err());
        for bad in [
            entry("\"C\"", "important", r1),
            entry("null", "important", r1),
            entry("\"A\"", "important", ""),
            entry("\"A\"", "uncovered", r1),
            entry("\"implementer\"", "important", r1),
            entry("\"A\"", "important", r#"{"id":"R9","extent":"full"}"#),
        ] {
            assert_eq!(check(&bad, true).unwrap_err().len(), 1, "{bad}");
        }
    }

    #[test]
    fn a_fitting_option_is_quoted_with_the_answer() {
        let question = Question::new("T", BODY);
        let mut answer = check(&entry("\"Keep\"", "uncovered", ""), true)
            .unwrap()
            .remove(0);
        assert_eq!(answer_text(&question, &answer), "Keep: as is — k\na");
        assert_eq!(mark(&answer), "keep");
        answer.choice = Some("other".to_string());
        assert_eq!(answer_text(&question, &answer), "a");
        assert_eq!(mark(&answer), "change");
    }
}
