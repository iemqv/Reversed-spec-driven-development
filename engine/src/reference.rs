use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    pub item: usize,
    pub text: String,
}

fn numbered_start(line: &str) -> Option<&str> {
    let indent = line.len() - line.trim_start().len();
    if indent > 3 {
        return None;
    }
    let rest = line.trim_start();
    let digits = rest.chars().take_while(char::is_ascii_digit).count();
    if digits == 0 {
        return None;
    }
    let after = &rest[digits..];
    let after = after
        .strip_prefix('.')
        .or_else(|| after.strip_prefix(')'))?;
    if !after.is_empty() && !after.starts_with(char::is_whitespace) {
        return None;
    }
    Some(after.trim())
}

fn bullet_start(line: &str) -> Option<&str> {
    if line.starts_with(char::is_whitespace) {
        return None;
    }
    line.strip_prefix("- ")
        .or_else(|| line.strip_prefix("* "))
        .map(str::trim)
}

fn collect_items(text: &str, start: impl Fn(&str) -> Option<&str>) -> Vec<String> {
    let mut items: Vec<String> = Vec::new();
    let mut open = false;
    for line in text.lines() {
        if let Some(first) = start(line) {
            items.push(first.to_string());
            open = true;
            continue;
        }
        let trimmed = line.trim();
        if trimmed.starts_with('#') {
            open = false;
            continue;
        }
        if trimmed.is_empty() {
            continue;
        }
        if open && let Some(last) = items.last_mut() {
            if !last.is_empty() {
                last.push(' ');
            }
            last.push_str(trimmed);
        }
    }
    items
}

pub fn parse(text: &str) -> Result<Vec<Item>> {
    let mut found = collect_items(text, numbered_start);
    if found.is_empty() {
        found = collect_items(text, bullet_start);
    }
    let items: Vec<Item> = found
        .into_iter()
        .enumerate()
        .map(|(index, text)| Item {
            item: index + 1,
            text,
        })
        .collect();
    if items.is_empty() {
        bail!(
            "the reference list has no numbered (`1. ...`) or bulleted (`- ...`) items to match against"
        );
    }
    if let Some(empty) = items.iter().find(|i| i.text.is_empty()) {
        bail!("reference item {} is empty", empty.item);
    }
    Ok(items)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbered_items_take_their_continuation_lines() {
        let text = "# My list\n\nWritten before any run.\n\n1. Length of the fade\n   and its curve.\n2) Where the button goes.\n\n## Notes\nnot an item\n";
        let items = parse(text).unwrap();
        assert_eq!(
            items,
            [
                Item {
                    item: 1,
                    text: "Length of the fade and its curve.".to_string()
                },
                Item {
                    item: 2,
                    text: "Where the button goes.".to_string()
                }
            ]
        );
    }

    #[test]
    fn bullets_are_numbered_in_order_and_empty_lists_fail() {
        let items = parse("- first\n  more\n- second\n").unwrap();
        assert_eq!(items[0].text, "first more");
        assert_eq!(items[1].item, 2);
        assert!(parse("just prose\n").is_err());
    }
}
