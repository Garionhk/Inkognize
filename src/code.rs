//! Notebook codes such as `A01`, and page codes such as `A01-12`.

use std::fmt;

/// I, O and Q look like digits, so they are never used.
const LETTERS: &[u8] = b"ABCDEFGHJKLMNPRSTUVWXYZ";
const PER_LETTER: usize = 99;
pub const MAX_NOTEBOOKS: usize = LETTERS.len() * PER_LETTER;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NotebookCode {
    letter: u8,
    number: u8,
}

impl NotebookCode {
    /// The code at a position in the order A01, A02, ... Z99.
    pub fn from_index(index: usize) -> Option<Self> {
        Some(Self {
            letter: *LETTERS.get(index / PER_LETTER)?,
            number: (index % PER_LETTER) as u8 + 1,
        })
    }

    /// Exactly one allowed letter and two digits.
    pub fn parse(text: &str) -> Option<Self> {
        match text.as_bytes() {
            [letter, tens @ b'0'..=b'9', ones @ b'0'..=b'9'] if LETTERS.contains(letter) => {
                let number = (tens - b'0') * 10 + ones - b'0';
                (number > 0).then_some(Self {
                    letter: *letter,
                    number,
                })
            }
            _ => None,
        }
    }

    /// Number of characters that differ.
    pub fn distance(self, other: Self) -> usize {
        let (a, b) = (self.to_string(), other.to_string());
        a.bytes().zip(b.bytes()).filter(|(a, b)| a != b).count()
    }
}

impl fmt::Display for NotebookCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}{:02}", self.letter as char, self.number)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PageCode {
    pub notebook: NotebookCode,
    pub page: Option<u32>,
}

impl PageCode {
    /// Read what a person wrote. The fixed positions of letter and digits
    /// settle look-alikes such as S/5 and B/8. `None` if it isn't a code.
    pub fn read(text: &str) -> Option<Self> {
        let text: Vec<char> = text
            .trim()
            .to_uppercase()
            .chars()
            .filter(|c| !c.is_whitespace())
            .map(|c| match c {
                '–' | '—' | '−' | '_' | '~' | '.' | '－' => '-',
                c => c,
            })
            .collect();
        let (head, tail) = text.split_at_checked(3)?;
        let code: String = [as_letter(head[0])?, as_digit(head[1])?, as_digit(head[2])?]
            .iter()
            .collect();
        let notebook = NotebookCode::parse(&code)?;
        let page = match tail {
            [] | ['-'] => None,
            ['-', digits @ ..] if digits.len() <= 4 => {
                let digits: String = digits.iter().map(|&c| as_digit(c)).collect::<Option<_>>()?;
                Some(digits.parse().ok().filter(|&n| n > 0)?)
            }
            _ => return None,
        };
        Some(Self { notebook, page })
    }
}

impl fmt::Display for PageCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.page {
            Some(page) => write!(f, "{}-{page}", self.notebook),
            None => self.notebook.fmt(f),
        }
    }
}

fn as_letter(c: char) -> Option<char> {
    Some(match c {
        '8' => 'B',
        '5' => 'S',
        '6' => 'G',
        '2' => 'Z',
        'A'..='Z' => c,
        _ => return None,
    })
}

fn as_digit(c: char) -> Option<char> {
    Some(match c {
        'O' | 'Q' | 'D' => '0',
        'I' | 'L' | '|' | '!' => '1',
        'Z' => '2',
        'S' => '5',
        'G' => '6',
        'B' => '8',
        '0'..='9' => c,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn there_are_2277_distinct_codes() {
        let all: std::collections::HashSet<_> =
            (0..).map_while(NotebookCode::from_index).collect();
        assert_eq!(all.len(), 2277);
        assert_eq!(MAX_NOTEBOOKS, 2277);
        assert_eq!(NotebookCode::from_index(0).unwrap().to_string(), "A01");
        assert_eq!(NotebookCode::from_index(99).unwrap().to_string(), "B01");
        assert_eq!(NotebookCode::from_index(2276).unwrap().to_string(), "Z99");
        assert!(all.iter().all(|c| NotebookCode::parse(&c.to_string()) == Some(*c)));
    }

    #[test]
    fn reads_lookalikes_by_position() {
        let read = |s| PageCode::read(s).map(|c| c.to_string());
        assert_eq!(read(" a01 - 12 ").as_deref(), Some("A01-12"));
        assert_eq!(read("8O5").as_deref(), Some("B05"));
        assert_eq!(read("5S8—l0").as_deref(), Some("S58-10"));
        assert_eq!(read("A01-").as_deref(), Some("A01"));
    }

    #[test]
    fn refuses_what_is_not_a_code() {
        for text in ["", "A1", "A00", "I01", "O12", "Q33", "A01-0", "A0112", "HELLO", "A01-12345", "筆記本"] {
            assert_eq!(PageCode::read(text), None, "{text}");
        }
    }
}
