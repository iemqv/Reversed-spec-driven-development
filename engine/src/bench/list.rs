//! The message of the list variants: questions, and as the last item a list
//! of decisions that stand unless the human objects.

use super::owner::{Answer, Question};
use crate::variant::rsdd::decision_violations;

pub const BEFORE: &str = "eval/prompts/list-before.md";
pub const AFTER: &str = "eval/prompts/list-after.md";
pub const MAX_LINES: usize = 20;

const HEADING: &str = "## Unless you object";
const NOTHING: &str = "Nothing else is open.";
const TITLE: &str = "Decisions that stand unless you object";
pub const INTRO_BEFORE: &str = "This is what will be done where the task leaves it open. Each line stands unless you object to it. Do you confirm this list?";
pub const INTRO_AFTER: &str = "This is what the code does now where the task leaves it open. Each line stands unless you object to it. Do you confirm this list?";
pub const STANDS: &str = "Every line that the answer does not correct stands as it is.";
pub const SEND_BACK: &str = "Your output breaks the output rules of your brief:\n\n{{PROBLEMS}}\nReturn the whole output again, corrected, in the required format.\n";

#[derive(Clone, Copy, PartialEq)]
pub enum Timing {
    Before,
    After,
}

#[derive(Default)]
struct Section {
    found: bool,
    lines: Vec<String>,
    /// Text that belongs to no line, such as an introduction.
    loose: Vec<String>,
    continued: bool,
}

fn section(text: &str) -> Section {
    let mut section = Section::default();
    let mut inside = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("## ") {
            inside = trimmed == HEADING;
            section.found |= inside;
            continue;
        }
        if !inside || trimmed.chars().all(|c| c == '`') {
            continue;
        }
        let item = ["- ", "* "]
            .iter()
            .find_map(|mark| line.strip_prefix(mark))
            .or_else(|| {
                let (number, rest) = line.split_once(". ")?;
                (!number.is_empty() && number.chars().all(|c| c.is_ascii_digit())).then_some(rest)
            });
        if let Some(item) = item {
            section.lines.push(item.trim().to_string());
        } else if let Some(last) = section.lines.last_mut() {
            last.push(' ');
            last.push_str(trimmed);
            section.continued = true;
        } else {
            section.loose.push(trimmed.to_string());
        }
    }
    section
}

pub fn lines(text: &str) -> Vec<String> {
    section(text).lines
}

/// The same rules for both timings; only the two labels differ.
pub fn violations(text: &str, timing: Timing, questions: usize) -> Vec<String> {
    let (now, keep) = match timing {
        Timing::Before => ("Default", "Default"),
        Timing::After => ("Now", "Keep"),
    };
    let mut found = decision_violations(text, questions, now, keep, false);
    let list = section(text);
    if !list.found {
        found.push(format!("the output has no `{HEADING}` section"));
        return found;
    }
    if list.lines.is_empty() && !list.loose.iter().any(|line| line == NOTHING) {
        found.push(format!(
            "the `{HEADING}` section has no lines and does not say `{NOTHING}`"
        ));
    }
    if !list.lines.is_empty() && !list.loose.is_empty() {
        found.push(format!(
            "the `{HEADING}` section has text outside its lines"
        ));
    }
    if list.lines.len() > MAX_LINES {
        found.push(format!(
            "{} lines in the list; at most {MAX_LINES} are allowed",
            list.lines.len()
        ));
    }
    if list.continued {
        found.push("a decision in the list takes more than one line".to_string());
    }
    found
}

/// The list as the human's last item.
pub fn item(lines: &[String], timing: Timing) -> Question {
    let intro = match timing {
        Timing::Before => INTRO_BEFORE,
        Timing::After => INTRO_AFTER,
    };
    // Not `Question::new`: a list never has options, whatever its lines say.
    Question {
        title: TITLE.to_string(),
        body: format!("{intro}\n\n{}", bullets(lines)),
        options: Vec::new(),
    }
}

fn bullets(lines: &[String]) -> String {
    lines
        .iter()
        .map(|line| format!("- {line}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The list and its answer in the coder's task.
pub fn task_text(number: usize, item: &Question, answer: &Answer) -> String {
    format!(
        "## {number}. {}\n\n{}\n\n**Answer:** {}\n\n{STANDS}\n\n",
        item.title,
        item.body,
        answer.answer.trim()
    )
}

/// The list and its answer in the fixer's spec.
pub fn spec_text(number: usize, item: &Question, answer: &Answer) -> String {
    let text = format!(
        "{number}. {}: {}\n\nAnswer: {}\n\n{STANDS}",
        item.title,
        item.body,
        answer.answer.trim()
    );
    format!(
        "{}\n   [keep, except what the answer corrects: change]\n",
        text.replace('\n', "\n   ").replace("\n   \n", "\n\n")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(now: &str, keep: &str, list: &str) -> String {
        format!(
            "## Decisions to confirm\n\n### 1. T\n- **{now}:** x\n- **Risk:** r\n- **Question:** q\n- **Options:**\n  - **{keep}:** k — k\n  - **A:** a — a\n\n{list}\n## Core of the change\n- [open, listed] z\n"
        )
    }

    #[test]
    fn both_timings_have_the_same_rules() {
        for (timing, now, keep) in [
            (Timing::Before, "Default", "Default"),
            (Timing::After, "Now", "Keep"),
        ] {
            let check = |list: &str| violations(&message(now, keep, list), timing, 4);
            let many = |n: usize| format!("## Unless you object\n{}", "- a line\n".repeat(n));
            assert!(check(&many(20)).is_empty());
            assert!(check("## Unless you object\n\nNothing else is open.\n").is_empty());
            for bad in [
                String::new(),
                "## Unless you object\n".to_string(),
                "## Unless you object\nHere it is:\n- a\n".to_string(),
                "## Unless you object\n- a\n  - b\n".to_string(),
                many(21),
            ] {
                assert_eq!(check(&bad).len(), 1, "{bad}");
            }
            assert_eq!(
                violations(&message(now, keep, &many(1)), timing, 0).len(),
                1
            );
        }
    }

    #[test]
    fn lines_are_read_up_to_the_next_section() {
        let text = message("Now", "Keep", "## Unless you object\n- a\n  more\n2. b\n");
        assert_eq!(lines(&text), ["a more", "b"]);
    }
}
