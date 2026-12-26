//! What a page is about: title, summary, keywords, names, dates and to-dos.

use serde::{Deserialize, Serialize};

use crate::{code::PageCode, search::Query};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Digest {
    pub title: String,
    pub summary: String,
    pub keywords: Vec<String>,
    pub names: Vec<String>,
    pub dates: Vec<String>,
    pub todos: Vec<String>,
}

/// The text without the page code and without what is ticked off already.
pub fn open_text(text: &str) -> String {
    let done = |line: &str| {
        let line = line.trim_start().to_lowercase();
        ["[x]", "[×]", "[✓]", "[v]", "☑", "☒", "✓", "✔"].iter().any(|mark| line.starts_with(mark))
    };
    let lines = text.lines().filter(|l| PageCode::read(l).is_none() && !done(l));
    lines.collect::<Vec<_>>().join("\n").trim().into()
}

/// Whether more of a text is Chinese than not, counting words.
pub fn is_chinese(text: &str) -> bool {
    let chinese = |c: char| ('\u{3400}'..='\u{9fff}').contains(&c);
    // About two characters make a word.
    let characters = text.chars().filter(|&c| chinese(c)).count();
    let words = text.split(|c: char| !c.is_alphabetic() || chinese(c)).filter(|w| w.len() > 1).count();
    characters / 2 > words
}

impl Digest {
    /// Keep only what the page really says. Models invent names and tasks.
    pub fn grounded(mut self, text: &str) -> Self {
        for (list, most) in [(&mut self.keywords, 8), (&mut self.names, 12), (&mut self.dates, 12), (&mut self.todos, 20)] {
            list.retain(|item| {
                let words = Query::new(item);
                !words.is_empty() && words.find(text, "").is_some()
            });
            tidy(list, most);
        }
        self.title = short(&self.title, 80);
        if PageCode::read(&self.title).is_some() {
            self.title.clear();
        }
        self.summary = short(&self.summary, 400);
        self
    }

    /// Limits for what the user types.
    pub fn trimmed(mut self) -> Self {
        for list in [&mut self.keywords, &mut self.names, &mut self.dates, &mut self.todos] {
            tidy(list, 50);
        }
        self.title = short(&self.title, 200);
        self.summary = short(&self.summary, 2000);
        self
    }

    /// Everything but the summary, for searching.
    pub fn words(&self) -> String {
        [&self.title, &self.keywords.join(" ")].map(String::as_str).join(" ")
    }
}

fn short(text: &str, most: usize) -> String {
    text.trim().chars().take(most).collect()
}

fn tidy(list: &mut Vec<String>, most: usize) {
    let mut seen = std::collections::HashSet::new();
    *list = list.iter().map(|i| short(i, 200)).filter(|i| !i.is_empty() && seen.insert(i.to_lowercase())).take(most).collect();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finished_items_and_the_code_are_left_out() {
        let text = "A01-20\nShelf\n[ ] order wood\n[x] measure\n☑ 買紙\n買膠水";
        assert_eq!(open_text(text), "Shelf\n[ ] order wood\n買膠水");
        assert!(is_chinese("書架計劃：下星期一前完成 A4"));
        assert!(!is_chinese("call the printer about paper\n買紙"));
    }

    #[test]
    fn invented_items_are_dropped() {
        let list = |items: &[&str]| items.iter().map(|i| i.to_string()).collect::<Vec<_>>();
        let digest = Digest {
            title: " Shelf ".into(),
            keywords: list(&["shelf", "Shelf", "carpentry", "書架"]),
            names: list(&["Peter", "Maria"]),
            todos: list(&["call Peter", "buy milk", ""]),
            ..Digest::default()
        };
        let digest = digest.grounded("Shelf project 書架計劃\ncall peter tomorrow");
        assert_eq!(digest.title, "Shelf");
        assert_eq!(digest.keywords, ["shelf", "書架"]);
        assert_eq!(digest.names, ["Peter"]);
        assert_eq!(digest.todos, ["call Peter"]);
    }
}
