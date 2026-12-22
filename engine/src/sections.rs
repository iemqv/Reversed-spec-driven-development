pub const DECISIONS_HEADING: &str = "## Decisions to confirm";
pub const NO_DECISIONS: &str = "No important decisions were found that the task left open.";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    pub number: Option<u32>,
    pub title: String,
    pub first_line: usize,
    pub last_line: usize,
    pub text: String,
}

#[derive(Debug, Clone, Default)]
pub struct DecisionSection {
    pub found: bool,
    pub blocks: Vec<Block>,
    pub preamble: String,
}

impl DecisionSection {
    pub fn says_no_decisions(&self) -> bool {
        self.preamble.contains(NO_DECISIONS)
    }
}

fn question_number(line: &str) -> Option<(Option<u32>, String)> {
    let rest = line.strip_prefix("### ")?;
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    let after = &rest[digits.len()..];
    let title = after.strip_prefix('.').unwrap_or(after).trim().to_string();
    Some((digits.parse().ok(), title))
}

fn is_filler(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed.is_empty() || trimmed.chars().all(|c| c == '`')
}

pub fn decision_section(text: &str) -> DecisionSection {
    let lines: Vec<&str> = text.lines().collect();
    let mut section = DecisionSection::default();
    let mut inside = false;
    let mut current: Option<(Option<u32>, String, usize)> = None;
    let mut preamble = Vec::new();
    let close = |current: &mut Option<(Option<u32>, String, usize)>,
                 end: usize,
                 blocks: &mut Vec<Block>| {
        if let Some((number, title, start)) = current.take() {
            let mut last = end;
            while last > start && is_filler(lines[last - 1]) {
                last -= 1;
            }
            blocks.push(Block {
                number,
                title,
                first_line: start,
                last_line: last,
                text: lines[start - 1..last].join("\n"),
            });
        }
    };
    for (index, line) in lines.iter().enumerate() {
        let number = index + 1;
        let trimmed = line.trim_end();
        if !inside {
            if trimmed == DECISIONS_HEADING {
                inside = true;
                section.found = true;
            }
            continue;
        }
        if trimmed.starts_with("## ") || trimmed == "##" {
            close(&mut current, number - 1, &mut section.blocks);
            inside = false;
            continue;
        }
        if let Some((num, title)) = question_number(trimmed) {
            close(&mut current, number - 1, &mut section.blocks);
            current = Some((num, title, number));
            continue;
        }
        if current.is_none() {
            preamble.push(*line);
        }
    }
    close(&mut current, lines.len(), &mut section.blocks);
    section.preamble = preamble.join("\n");
    section
}
