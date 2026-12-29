//! Finds words in the text of pages. Pure: no I/O.
//!
//! Every page is looked through each time. That takes milliseconds for
//! thousands of pages, finds Chinese words of any length, and allows the small
//! mistakes that reading handwriting causes.

use std::{collections::HashSet, sync::LazyLock};

/// How well a page fits. Better ones are larger.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Fit {
    /// Only with a small spelling difference.
    Near,
    Exact,
}

/// Part of a sentence, and whether it was searched for.
pub type Part = (String, bool);

pub struct Query(Vec<Vec<char>>);

const AROUND: usize = 40;

impl Query {
    /// Words divided by spaces. A page must have all of them.
    pub fn new(text: &str) -> Self {
        Self(text.split_whitespace().map(|w| w.chars().map(fold).collect()).take(10).collect())
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Search one page. `label` is its code and the notebook's title.
    /// Typed text has no mistakes from reading, so its words must be `exact`.
    /// Returns the parts to show, or None if a word is missing.
    pub fn find(&self, text: &str, label: &str, exact: bool) -> Option<(Fit, Vec<Part>)> {
        let page = Folded::new(text);
        let label = Folded::new(label);
        let mut fit = Fit::Exact;
        let mut hits: Vec<(usize, usize)> = Vec::new();
        for word in &self.0 {
            let same = page.exact(word);
            if !same.is_empty() {
                hits.extend(same);
            } else if label.exact(word).is_empty() {
                if exact {
                    return None;
                }
                let near = page.near(word);
                if near.is_empty() {
                    return None;
                }
                fit = Fit::Near;
                hits.extend(near);
            }
        }
        Some((fit, excerpt(text, hits)))
    }
}

impl Query {
    /// The numbers of the lines with a searched word, from 0.
    pub fn lines(&self, text: &str) -> Vec<usize> {
        let page = Folded::new(text);
        let mut line = 0;
        let of: Vec<usize> = text.chars().map(|c| { let this = line; line += usize::from(c == '\n'); this }).collect();
        let mut out: Vec<usize> = Vec::new();
        for word in &self.0 {
            let exact = page.exact(word);
            let hits = if exact.is_empty() { page.near(word) } else { exact };
            out.extend(hits.iter().flat_map(|&(from, to)| of[from]..=of[to - 1]));
        }
        out.sort_unstable();
        out.dedup();
        out
    }
}

/// The words of a text, to compare pages: longer words, and pairs of Chinese
/// characters.
pub fn words(text: &str) -> HashSet<String> {
    let chars = Folded::new(text).chars;
    let mut out: HashSet<String> = HashSet::new();
    for part in chars.split(|&c| !c.is_alphanumeric() || is_cjk(c)) {
        if part.len() >= 4 {
            out.insert(part.iter().collect());
        }
    }
    out.extend(chars.windows(2).filter(|w| w.iter().all(|&c| is_cjk(c))).map(|w| w.iter().collect::<String>()));
    out
}

/// The simplified form of Chinese characters from U+4E00 to U+9FFF. The file has the traditional ones and the usual
/// variants, and after an empty line the simplified ones in the same order.
static SIMPLIFIED: LazyLock<Vec<char>> = LazyLock::new(|| {
    let mut out: Vec<char> = ('\u{4e00}'..='\u{9fff}').collect();
    let file = include_str!("simplified.txt").replace('\r', "");
    let (from, to) = file.split_once("\n\n").unwrap_or_default();
    let letters = |text: &str| text.chars().filter(|c| *c != '\n').collect::<Vec<_>>();
    for (from, to) in letters(from).into_iter().zip(letters(to)) {
        out[from as usize - 0x4e00] = to;
    }
    out
});

/// Whether a Chinese character is not in the text, but its other form is: 书 for 書.
pub fn only_other_form(c: char, text: &str) -> bool {
    is_cjk(c) && !text.contains(c) && text.chars().any(|other| is_cjk(other) && fold(other) == fold(c))
}

/// Lower case, without accents, Chinese in its simplified form, and full-width letters and digits as normal ones.
fn fold(c: char) -> char {
    let c = match c {
        '\u{ff01}'..='\u{ff5e}' => char::from_u32(c as u32 - 0xfee0).unwrap_or(c),
        c => c,
    };
    match c.to_lowercase().next().unwrap_or(c) {
        '\u{2018}' | '\u{2019}' => '\'',
        '\u{201c}' | '\u{201d}' => '"',
        'à'..='å' | 'ā' | 'ă' | 'ą' => 'a',
        'ç' | 'ć' | 'č' => 'c',
        'è'..='ë' | 'ē' | 'ė' | 'ę' | 'ě' => 'e',
        'ì'..='ï' | 'ī' | 'į' => 'i',
        'ñ' | 'ń' | 'ň' => 'n',
        'ò'..='ö' | 'ø' | 'ō' | 'ő' => 'o',
        'ś' | 'š' => 's',
        'ù'..='ü' | 'ū' | 'ů' | 'ű' => 'u',
        'ý' | 'ÿ' => 'y',
        'ź' | 'ż' | 'ž' => 'z',
        c @ '\u{4e00}'..='\u{9fff}' => SIMPLIFIED[c as usize - 0x4e00],
        c => c,
    }
}

/// Written without spaces between words.
fn is_cjk(c: char) -> bool {
    matches!(c, '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}' | '\u{f900}'..='\u{faff}' | '\u{20000}'..='\u{3ffff}')
}

struct Folded {
    chars: Vec<char>,
    /// Where each character is in the original, counted in characters.
    at: Vec<usize>,
}

impl Folded {
    fn new(text: &str) -> Self {
        let mut out = Self { chars: Vec::new(), at: Vec::new() };
        let all: Vec<char> = text.chars().collect();
        for (i, &c) in all.iter().enumerate() {
            if c.is_whitespace() {
                // Chinese words continue on the next line.
                let next = all[i..].iter().find(|c| !c.is_whitespace());
                let inside = out.chars.last().is_some_and(|&c| is_cjk(c)) && next.is_some_and(|&c| is_cjk(c));
                if inside || out.chars.last() == Some(&' ') {
                    continue;
                }
                out.chars.push(' ');
            } else {
                out.chars.push(fold(c));
            }
            out.at.push(i);
        }
        out
    }

    /// From a place in the folded text to one in the original.
    fn original(&self, start: usize, len: usize) -> (usize, usize) {
        (self.at[start], self.at[start + len - 1] + 1)
    }

    fn exact(&self, word: &[char]) -> Vec<(usize, usize)> {
        let found = self.chars.windows(word.len()).enumerate().filter(|(_, w)| *w == word);
        found.map(|(i, _)| self.original(i, word.len())).collect()
    }

    /// Places that differ by one character, or by two in long words.
    fn near(&self, word: &[char]) -> Vec<(usize, usize)> {
        let n = word.len();
        if word.iter().all(|&c| is_cjk(c)) {
            // One wrong character. In shorter words that would fit anything.
            let differ = |w: &[char]| w.iter().zip(word).filter(|(a, b)| a != b).count();
            let found = self.chars.windows(n).enumerate().filter(|(_, w)| n >= 3 && differ(w) == 1 && w.iter().all(|&c| is_cjk(c)));
            return found.map(|(i, _)| self.original(i, n)).collect();
        }
        // Numbers must be right: 1200 is not 1300.
        if n < 4 || !word.iter().all(|c| c.is_alphabetic()) {
            return Vec::new();
        }
        let allowed = if n >= 8 { 2 } else { 1 };
        let mut out = Vec::new();
        let mut start = 0;
        for found in self.chars.split(|c| !c.is_alphanumeric()) {
            if (n - allowed..=n + allowed).contains(&found.len()) && distance(found, word) <= allowed {
                out.push(self.original(start, found.len()));
            }
            start += found.len() + 1;
        }
        out
    }
}

/// How many letters to add, remove or change.
fn distance(a: &[char], b: &[char]) -> usize {
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.iter().enumerate() {
        let mut corner = i;
        row[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let change = corner + usize::from(x != y);
            corner = row[j + 1];
            row[j + 1] = change.min(corner + 1).min(row[j] + 1);
        }
    }
    row[b.len()]
}

/// The text around the first hit, with every hit in it marked.
fn excerpt(text: &str, mut hits: Vec<(usize, usize)>) -> Vec<Part> {
    let chars: Vec<char> = text.chars().map(|c| if c.is_whitespace() { ' ' } else { c }).collect();
    hits.sort_unstable();
    let (first, last) = hits.first().copied().unwrap_or((0, 0));
    let from = first.saturating_sub(AROUND);
    let to = (last + 2 * AROUND).min(chars.len());
    let mut parts: Vec<Part> = Vec::new();
    let mut push = |from: usize, to: usize, hit| {
        if from < to {
            parts.push((chars[from..to].iter().collect(), hit));
        }
    };
    let mut at = from;
    for (start, end) in hits {
        let start = start.max(at);
        // Half a word at the end would look like a hit of its own.
        if start < end && end <= to {
            push(at, start, false);
            push(start, end, true);
            at = end;
        }
    }
    push(at, to, false);
    if from > 0 {
        parts.insert(0, ("…".into(), false));
    }
    if to < chars.len() {
        parts.push(("…".into(), false));
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = "Call the PRINTER about paper\nbudget: 1200 for March\n今日開會討論新\n產品，書架尺寸要再量一次";

    fn hits(query: &str) -> Option<(Fit, Vec<String>)> {
        let (fit, parts) = Query::new(query).find(PAGE, "A01-12 Garden ideas", false)?;
        Some((fit, parts.into_iter().filter(|p| p.1).map(|p| p.0).collect()))
    }

    fn found(fit: Fit, words: &[&str]) -> Option<(Fit, Vec<String>)> {
        Some((fit, words.iter().map(|w| w.to_string()).collect()))
    }

    #[test]
    fn words_in_both_languages_are_found() {
        assert_eq!(hits("printer"), found(Fit::Exact, &["PRINTER"]));
        assert_eq!(hits("paper call"), found(Fit::Exact, &["Call", "paper"]));
        assert_eq!(hits("１２００"), found(Fit::Exact, &["1200"]));
        assert_eq!(hits("書架"), found(Fit::Exact, &["書架"]));
        // Across the end of a line.
        assert_eq!(hits("新產品"), found(Fit::Exact, &["新 產品"]));
        assert_eq!(hits("printer missing"), None);
        assert_eq!(hits("電話"), None);
    }

    #[test]
    fn small_mistakes_are_forgiven_but_numbers_are_not() {
        assert_eq!(hits("printar"), found(Fit::Near, &["PRINTER"]));
        assert_eq!(hits("書架尺村"), found(Fit::Near, &["書架尺寸"]));
        assert_eq!(hits("書房"), None);
        assert_eq!(hits("1300"), None);
        assert_eq!(hits("cat"), None);
    }

    #[test]
    fn typed_words_must_be_the_same() {
        let typed = |query: &str, text: &str| Query::new(query).find(text, "Garden", true).map(|f| f.0);
        assert_eq!(typed("pound", "Lost and found"), None);
        assert_eq!(typed("書架尺村", "書架尺寸"), None);
        assert_eq!(typed("pound", "Compound interest"), Some(Fit::Exact));
        assert_eq!(typed("garden pound", "A POUND of flour"), Some(Fit::Exact));
        assert_eq!(typed("cafe don't", "Café: don\u{2019}t forget"), Some(Fit::Exact));
    }

    #[test]
    fn traditional_and_simplified_chinese_find_each_other() {
        let marked = |query: &str, text: &str| {
            let (_, parts) = Query::new(query).find(text, "", true)?;
            Some(parts.into_iter().filter(|p| p.1).map(|p| p.0).collect::<Vec<_>>())
        };
        for (query, text) in [("雨傘", "今天买雨伞"), ("雨伞", "今日買雨傘"), ("头发", "頭髮"), ("裡面", "裏面"), ("台灣", "臺湾"), ("什么", "什麼"), ("綫", "線"), ("時鐘", "时锺")] {
            // The page keeps its own characters.
            let found = marked(query, text).unwrap_or_else(|| panic!("{query} in {text}"));
            assert!(found.len() == 1 && text.contains(&found[0]), "{query} in {text}: {found:?}");
        }
        assert_eq!(marked("雨傘", "雨衣"), None);
        assert_eq!(words("書架尺寸"), words("书架尺寸"));
    }

    #[test]
    fn code_and_title_count_without_a_mark_in_the_text() {
        assert_eq!(hits("a01-12"), found(Fit::Exact, &[]));
        assert_eq!(hits("garden march"), found(Fit::Exact, &["March"]));
        assert_eq!(Query::new("a01").find("", "A01", false).unwrap().1, []);
    }

    #[test]
    fn a_long_page_is_cut_around_the_hit() {
        let text = format!("{}needle{}", "x ".repeat(200), " y".repeat(200));
        let (_, parts) = Query::new("needle").find(&text, "", false).unwrap();
        assert_eq!(parts.first().unwrap().0, "…");
        assert_eq!(parts.last().unwrap().0, "…");
        assert_eq!(parts[2], ("needle".into(), true));
        assert!(parts.iter().map(|p| p.0.chars().count()).sum::<usize>() < 140);
    }
}
