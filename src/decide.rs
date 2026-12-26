//! Decides which notebook a page belongs to. Pure rules, no I/O.
//!
//! The rule that matters most: never misfile silently. When the signals are
//! weak or contradict each other, ask.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::code::{NotebookCode, PageCode};

pub type NotebookId = i64;

/// What was read in the corner of a page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct CodeRead {
    /// The box was found and every reading of it gave the same code.
    pub clear: bool,
    /// Whether a drawn box was found.
    pub boxed: bool,
    /// Every distinct valid code that was read, as text.
    pub codes: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Paper {
    Agrees,
    Disagrees,
    /// Nothing measurable to compare, for example on blank paper.
    Unknown,
}

pub struct Evidence<'a> {
    pub read: &'a CodeRead,
    /// Notebook of the other page in the same photo, if its own code settled it.
    pub facing: Option<NotebookId>,
    /// Notebook chosen for the batch being captured.
    pub batch: Option<NotebookId>,
    /// Notebooks that seem to fit for weaker reasons, best first. They only
    /// decide what to suggest. No page is ever filed because of them.
    pub hints: &'a [(NotebookId, &'static str)],
    /// All active notebooks, and how their paper compares with this page.
    pub notebooks: &'a BTreeMap<NotebookId, (NotebookCode, Paper)>,
}

/// A short machine-readable reason. The UI turns it into a sentence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reason {
    pub key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

pub fn reason(key: &str) -> Reason {
    Reason { key: key.into(), detail: None }
}

pub fn reason_with(key: &str, detail: impl ToString) -> Reason {
    Reason { key: key.into(), detail: Some(detail.to_string()) }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// `check` marks the page so the user can glance at it.
    File { notebook: NotebookId, check: bool },
    /// Best candidates first, at most three.
    Ask { candidates: Vec<NotebookId> },
    NewNotebook { code: NotebookCode },
    Unsorted,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decision {
    pub action: Action,
    pub page: Option<u32>,
    pub reasons: Vec<Reason>,
}

pub fn decide(e: &Evidence) -> Decision {
    let codes: Vec<PageCode> = e.read.codes.iter().filter_map(|c| PageCode::read(c)).collect();
    // A number is only trusted when the readings didn't contradict each other.
    let page = match &codes[..] {
        [only] => only.page,
        _ => None,
    };
    let paper = |id: &NotebookId| e.notebooks.get(id).map_or(Paper::Unknown, |n| n.1);
    let find = |code: NotebookCode| {
        e.notebooks.iter().find(|(_, n)| n.0 == code).map(|(id, _)| *id)
    };
    let done = |action, reasons| Decision { action, page, reasons };

    if let ([code], true) = (&codes[..], e.read.clear) {
        let mut reasons = vec![reason_with("code_clear", code)];
        let Some(id) = find(code.notebook) else {
            reasons.push(reason("code_unregistered"));
            return done(Action::NewNotebook { code: code.notebook }, reasons);
        };
        if let Some(other) = e.facing.filter(|&f| f != id) {
            reasons.push(reason("facing_disagrees"));
            return done(Action::Ask { candidates: vec![id, other] }, reasons);
        }
        return match paper(&id) {
            Paper::Disagrees => {
                reasons.push(reason("paper_disagrees"));
                let mut candidates = vec![id];
                extend(&mut candidates, e.batch);
                extend(&mut candidates, by_paper(e));
                done(Action::Ask { candidates }, reasons)
            }
            look => {
                if look == Paper::Agrees {
                    reasons.push(reason("paper_agrees"));
                }
                // The user may have changed books and forgotten the batch.
                let check = e.batch.is_some_and(|b| b != id);
                if check {
                    reasons.push(reason("batch_disagrees"));
                }
                done(Action::File { notebook: id, check }, reasons)
            }
        };
    }

    if !codes.is_empty() {
        let mut reasons: Vec<_> = codes.iter().map(|c| reason_with("code_unclear", c)).collect();
        let mut close: Vec<NotebookId> = Vec::new();
        for wanted in 0..=1 {
            for code in &codes {
                extend(
                    &mut close,
                    e.notebooks
                        .iter()
                        .filter(|(_, n)| n.0.distance(code.notebook) == wanted)
                        .map(|(id, _)| *id),
                );
            }
            // An exact match beats every near one.
            if !close.is_empty() {
                break;
            }
        }
        // Another strong signal that names a different book must not be ignored.
        let other = e.facing.or(e.batch).filter(|id| !close.contains(id));
        if let ([id], None) = (&close[..], other)
            && paper(id) == Paper::Agrees
        {
            reasons.push(reason("paper_agrees"));
            return done(Action::File { notebook: *id, check: true }, reasons);
        }
        if !close.is_empty() {
            close.truncate(if other.is_some() { 2 } else { 3 });
            extend(&mut close, other);
            return done(Action::Ask { candidates: close }, reasons);
        }
        // Nothing registered looks like it: fall through to the other signals.
        let mut fallback = without_code(e, None);
        // Something is written there that contradicts them, so never silently.
        if let Action::File { check, .. } = &mut fallback.action {
            *check = true;
        }
        reasons.append(&mut fallback.reasons);
        fallback.reasons = reasons;
        return fallback;
    }

    without_code(e, page)
}

fn without_code(e: &Evidence, page: Option<u32>) -> Decision {
    let mut reasons = vec![reason("no_code")];
    let paper = |id: &NotebookId| e.notebooks.get(id).map_or(Paper::Unknown, |n| n.1);
    let action = if let Some(id) = e.facing {
        reasons.push(reason("facing_agrees"));
        if let Some(batch) = e.batch.filter(|&b| b != id) {
            reasons.push(reason("batch_disagrees"));
            Action::Ask { candidates: vec![id, batch] }
        } else {
            Action::File { notebook: id, check: false }
        }
    } else if let Some(id) = e.batch.filter(|id| e.notebooks.contains_key(id)) {
        reasons.push(reason("batch"));
        match paper(&id) {
            Paper::Disagrees => {
                reasons.push(reason("paper_disagrees"));
                let mut candidates = vec![id];
                extend(&mut candidates, by_paper(e));
                Action::Ask { candidates }
            }
            Paper::Agrees => {
                reasons.push(reason("paper_agrees"));
                Action::File { notebook: id, check: false }
            }
            Paper::Unknown => {
                reasons.push(reason("paper_unknown"));
                Action::File { notebook: id, check: true }
            }
        }
    } else {
        let alike = by_paper(e);
        // Same paper and a hint first, then either of them alone.
        let hints = || e.hints.iter().map(|h| h.0).filter(|id| paper(id) != Paper::Disagrees);
        let mut candidates = Vec::new();
        extend(&mut candidates, hints().filter(|id| paper(id) == Paper::Agrees));
        extend(&mut candidates, hints());
        extend(&mut candidates, alike.iter().copied());
        if candidates.iter().any(|id| alike.contains(id)) {
            reasons.push(reason("paper_only"));
        }
        for (id, key) in e.hints {
            if let Some(n) = e.notebooks.get(id).filter(|_| candidates.contains(id)) {
                reasons.push(reason_with(key, n.0));
            }
        }
        if candidates.is_empty() { Action::Unsorted } else { Action::Ask { candidates } }
    };
    Decision { action, page, reasons }
}

/// Up to three notebooks with matching paper, newest first.
fn by_paper(e: &Evidence) -> Vec<NotebookId> {
    let matching = e.notebooks.iter().rev().filter(|(_, n)| n.1 == Paper::Agrees);
    matching.map(|(id, _)| *id).take(3).collect()
}

/// Append without repeats, up to three in total.
fn extend(list: &mut Vec<NotebookId>, more: impl IntoIterator<Item = NotebookId>) {
    for id in more {
        if list.len() < 3 && !list.contains(&id) {
            list.push(id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Paper::*;

    struct Case {
        read: CodeRead,
        facing: Option<i64>,
        batch: Option<i64>,
        hints: Vec<(i64, &'static str)>,
        books: BTreeMap<i64, (NotebookCode, Paper)>,
    }

    /// Notebooks 1 = A01, 2 = A02, 3 = B77.
    fn case(clear: bool, codes: &[&str], papers: [Paper; 3]) -> Case {
        let code = |c| NotebookCode::parse(c).unwrap();
        Case {
            read: CodeRead {
                clear,
                boxed: clear,
                codes: codes.iter().map(|c| c.to_string()).collect(),
            },
            facing: None,
            batch: None,
            hints: Vec::new(),
            books: BTreeMap::from([
                (1, (code("A01"), papers[0])),
                (2, (code("A02"), papers[1])),
                (3, (code("B77"), papers[2])),
            ]),
        }
    }

    impl Case {
        fn run(&self) -> Decision {
            decide(&Evidence {
                read: &self.read,
                facing: self.facing,
                batch: self.batch,
                hints: &self.hints,
                notebooks: &self.books,
            })
        }
    }

    fn file(notebook: i64, check: bool) -> Action {
        Action::File { notebook, check }
    }
    fn ask(candidates: &[i64]) -> Action {
        Action::Ask { candidates: candidates.to_vec() }
    }

    #[test]
    fn clear_code() {
        let d = case(true, &["A01-12"], [Agrees, Unknown, Unknown]).run();
        assert_eq!((d.action, d.page), (file(1, false), Some(12)));
        let d = case(true, &["A01-12"], [Disagrees, Agrees, Unknown]).run();
        assert_eq!(d.action, ask(&[1, 2]));
        let d = case(true, &["C05"], [Agrees; 3]).run();
        assert_eq!(d.action, Action::NewNotebook { code: NotebookCode::parse("C05").unwrap() });
    }

    #[test]
    fn unclear_code() {
        // One close code and matching paper.
        let d = case(false, &["B71-3"], [Unknown, Unknown, Agrees]).run();
        assert_eq!((d.action, d.page), (file(3, true), Some(3)));
        // One close code, but the paper says nothing.
        assert_eq!(case(false, &["B71"], [Unknown; 3]).run().action, ask(&[3]));
        // Several close codes.
        assert_eq!(case(false, &["A03"], [Agrees; 3]).run().action, ask(&[1, 2]));
        // Readings contradict each other: ask, and drop the page number.
        let d = case(false, &["A01-1", "A02-1"], [Agrees; 3]).run();
        assert_eq!((d.action, d.page), (ask(&[1, 2]), None));
    }

    #[test]
    fn signals_that_contradict_are_never_silent() {
        let mut c = case(true, &["A01"], [Agrees; 3]);
        c.batch = Some(3);
        assert_eq!(c.run().action, file(1, true));
        c.facing = Some(2);
        assert_eq!(c.run().action, ask(&[1, 2]));

        let mut c = case(false, &["B71"], [Agrees; 3]);
        c.batch = Some(1);
        assert_eq!(c.run().action, ask(&[3, 1]));

        // An unknown code is written on a page of a batch.
        let mut c = case(false, &["K55"], [Agrees; 3]);
        c.batch = Some(1);
        assert_eq!(c.run().action, file(1, true));

        let mut c = case(false, &[], [Agrees; 3]);
        (c.facing, c.batch) = (Some(1), Some(2));
        assert_eq!(c.run().action, ask(&[1, 2]));
    }

    #[test]
    fn no_code() {
        let mut c = case(false, &[], [Unknown; 3]);
        assert_eq!(c.run().action, Action::Unsorted);
        c.facing = Some(2);
        assert_eq!(c.run().action, file(2, false));

        let mut c = case(false, &[], [Agrees, Disagrees, Unknown]);
        assert_eq!(c.run().action, ask(&[1]));
        c.batch = Some(1);
        assert_eq!(c.run().action, file(1, false));
        c.batch = Some(2);
        assert_eq!(c.run().action, ask(&[2, 1]));
        c.batch = Some(3);
        assert_eq!(c.run().action, file(3, true));
    }

    #[test]
    fn hints_only_suggest() {
        let mut c = case(false, &[], [Agrees, Agrees, Unknown]);
        assert_eq!(c.run().action, ask(&[2, 1]));
        c.hints = vec![(1, "neighbour")];
        assert_eq!(c.run().action, ask(&[1, 2]));
        c.hints = vec![(3, "topics"), (1, "neighbour")];
        assert_eq!(c.run().action, ask(&[1, 3, 2]));
        // Even when everything points to one notebook.
        let mut c = case(false, &[], [Agrees, Disagrees, Disagrees]);
        c.hints = vec![(1, "neighbour"), (1, "topics"), (2, "topics")];
        assert_eq!(c.run().action, ask(&[1]));
    }
}
