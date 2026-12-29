//! The little Markdown that typed notes need outside the browser: finding
//! pictures and to-dos, reading the lines at the top, and plain text for PDF
//! and Word.

use crate::digest::Digest;

/// The information between two lines of `---` at the top of a note.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Front {
    pub title: String,
    pub tags: Vec<String>,
    /// As written, such as `2026-12-27 14:33`.
    pub created: String,
    /// Written by Inkognize itself, for this page.
    pub page: Option<String>,
}

fn unquote(value: &str) -> String {
    let value = value.trim();
    if value.len() > 1 && value.starts_with('"') && value.ends_with('"') {
        return serde_json::from_str(value).unwrap_or_else(|_| value[1..value.len() - 1].into());
    }
    if value.len() > 1 && value.starts_with('\'') && value.ends_with('\'') {
        return value[1..value.len() - 1].replace("''", "'");
    }
    value.into()
}

fn items(value: &str) -> Vec<String> {
    let value = value.trim();
    let list = value.strip_prefix('[').and_then(|v| v.strip_suffix(']')).unwrap_or(value);
    list.split(',').map(unquote).filter(|v| !v.is_empty()).collect()
}

/// Split a note into the information at its top and its text.
pub fn front(note: &str) -> (Front, &str) {
    let mut front = Front::default();
    let Some(rest) = note.strip_prefix("---\n") else { return (front, note) };
    let Some((head, body)) = rest.split_once("\n---\n").or_else(|| Some((rest.strip_suffix("\n---")?, ""))) else { return (front, note) };
    // Between two rules there can also just be text.
    if !head.lines().all(|l| l.trim().is_empty() || l.starts_with([' ', '\t', '-', '#']) || l.contains(':')) {
        return (front, note);
    }
    let mut last = "";
    let mut notebook = String::new();
    for line in head.lines() {
        let (key, value) = match line.trim_start().strip_prefix("- ") {
            Some(item) => (last, item),
            None if line.starts_with([' ', '\t']) => continue,
            None => match line.split_once(':') {
                Some(pair) => pair,
                None => continue,
            },
        };
        last = key;
        if value.trim().is_empty() {
            continue;
        }
        match key.trim().to_lowercase().as_str() {
            "title" => front.title = unquote(value),
            "tags" | "tag" | "keywords" => front.tags.extend(items(value)),
            "created" | "date" | "created_at" | "created_time" if front.created.is_empty() => front.created = unquote(value),
            "page" => front.page = Some(unquote(value)),
            "notebook" => notebook = unquote(value),
            _ => {}
        }
    }
    // Both fit together only in notes that Inkognize has written.
    front.page = front.page.filter(|page| crate::code::PageCode::read(page.trim_end_matches(|c: char| c.is_ascii_lowercase())).is_some() && page.split('-').next() == notebook.split(' ').next());
    (front, body)
}

/// Every line, and whether it is part of a block of code.
fn lines(text: &str) -> impl Iterator<Item = (&str, bool)> {
    let mut fence: Option<&str> = None;
    text.split('\n').map(move |line| {
        let start = line.trim_start();
        let mark = ["```", "~~~"].into_iter().find(|m| start.starts_with(m));
        match (fence, mark) {
            (None, Some(mark)) => {
                fence = Some(mark);
                (line, true)
            }
            (Some(open), Some(mark)) if open == mark => {
                fence = None;
                (line, true)
            }
            (open, _) => (line, open.is_some()),
        }
    })
}

/// `- [ ] task` as whether it is done, and the task.
fn task(line: &str) -> Option<(bool, &str)> {
    let line = line.trim_start().trim_start_matches(['>', ' ']);
    let rest = line.strip_prefix(['-', '*', '+']).or_else(|| line.trim_start_matches(|c: char| c.is_ascii_digit()).strip_prefix(['.', ')']))?;
    let rest = rest.strip_prefix(' ')?.trim_start().strip_prefix('[')?;
    let mark = rest.chars().next()?;
    Some((mark != ' ', rest[mark.len_utf8()..].strip_prefix("] ")?.trim()))
}

/// What a typed note is about. Its author has said it, so no model is asked.
pub fn digest(title: &str, tags: Vec<String>, text: &str) -> Digest {
    let todos = lines(text).filter(|l| !l.1).filter_map(|(line, _)| task(line)).filter(|t| !t.0).map(|t| plain(t.1)).collect();
    Digest { title: title.into(), keywords: tags, todos, ..Digest::default() }.trimmed()
}

/// `#tags` in the text. Obsidian allows no tags of digits alone.
pub fn tags(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for (line, _) in lines(text).filter(|l| !l.1) {
        for word in line.split_whitespace().filter_map(|w| w.strip_prefix('#')) {
            let tag: String = word.chars().take_while(|&c| c.is_alphanumeric() || matches!(c, '-' | '_' | '/')).collect();
            if tag.chars().any(|c| !c.is_numeric()) && !out.contains(&tag) {
                out.push(tag);
            }
        }
    }
    out
}

/// Whether a name looks like a picture that can be shown.
pub fn is_picture(name: &str) -> bool {
    let name = name.to_lowercase();
    [".png", ".jpg", ".jpeg", ".webp", ".gif", ".heic", ".heif"].iter().any(|end| name.ends_with(end))
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let hex = (bytes[i] == b'%').then(|| text.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok())).flatten();
        out.push(hex.unwrap_or(bytes[i]));
        i += if hex.is_some() { 3 } else { 1 };
    }
    String::from_utf8(out).unwrap_or_else(|_| text.into())
}

/// Ask for the new name of every picture in a note. Pictures in code, on the
/// web, or without a new name stay as they are written.
pub fn map_pictures(text: &str, mut name: impl FnMut(&str) -> Option<String>) -> String {
    replace_pictures(text, |alt, target| Some(format!("![{alt}]({})", name(target)?)))
}

/// The names of the pictures in a note.
pub fn pictures(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    replace_pictures(text, |_, name| {
        out.push(name.to_owned());
        None
    });
    out
}

/// Put something else in the place of every picture.
pub fn replace_pictures(text: &str, mut new: impl FnMut(&str, &str) -> Option<String>) -> String {
    let mut out = String::with_capacity(text.len());
    for (n, (line, code)) in lines(text).enumerate() {
        if n > 0 {
            out.push('\n');
        }
        if code {
            out += line;
            continue;
        }
        let mut rest = line;
        while !rest.is_empty() {
            if let Some((length, alt, target)) = picture(rest) {
                let web = target.contains("://") || target.starts_with("data:");
                match (!web && is_picture(&target)).then(|| new(&alt.replace(['[', ']'], ""), &target)).flatten() {
                    Some(new) => out += &new,
                    None => out += &rest[..length],
                }
                rest = &rest[length..];
                continue;
            }
            // Code in a line, and signs that are meant as they are.
            let length = match rest.as_bytes()[0] {
                b'`' => rest[1..].find('`').map_or(1, |end| end + 2),
                b'\\' => 1 + rest[1..].chars().next().map_or(0, char::len_utf8),
                _ => rest.chars().next().map_or(1, char::len_utf8),
            };
            out += &rest[..length];
            rest = &rest[length..];
        }
    }
    out
}

/// A picture at the start of `text`: its length, description and address.
fn picture(text: &str) -> Option<(usize, String, String)> {
    if let Some(inner) = text.strip_prefix("![[") {
        let end = inner.find("]]")?;
        let mut parts = inner[..end].split('|');
        let target = parts.next()?.split('#').next()?.trim();
        // `|300` is a width, not a description.
        let alt = parts.find(|p| !p.chars().all(|c| c.is_ascii_digit() || c == 'x')).unwrap_or_default();
        return Some((end + 5, alt.trim().into(), target.into()));
    }
    if let Some(inner) = text.strip_prefix("![") {
        let middle = inner.find("](")?;
        let after = &inner[middle + 2..];
        let mut depth = 0;
        let end = after.char_indices().find(|&(_, c)| {
            depth += i32::from(c == '(') - i32::from(c == ')');
            depth < 0
        })?.0;
        let target = after[..end].trim();
        let target = match target.strip_prefix('<').and_then(|t| t.split_once('>')) {
            Some((target, _)) => target,
            // A title can follow: `a.png "A lamp"`.
            None => target.split_once(" \"").map_or(target, |t| t.0),
        };
        return Some((middle + end + 5, inner[..middle].split('|').next()?.into(), percent_decode(target.trim())));
    }
    // Joplin writes pictures with a size like this.
    if text.starts_with("<img ") {
        let end = text.find('>')?;
        let target = text[..end].split_once("src=\"")?.1.split('"').next()?;
        return Some((end + 1, String::new(), percent_decode(target)));
    }
    None
}

#[derive(Debug, PartialEq)]
pub enum Block {
    /// 1 to 6 for headings, 0 for everything else.
    Line(u8, String),
    Picture(String),
    Gap,
}

/// The note without signs for formatting, for files that show only text.
pub fn blocks(text: &str) -> Vec<Block> {
    let mut out = Vec::new();
    for (line, code) in lines(text) {
        if code {
            if !["```", "~~~"].iter().any(|m| line.trim_start().starts_with(m)) {
                out.push(Block::Line(0, line.into()));
            }
            continue;
        }
        // The line under the head of a table says nothing.
        if line.contains("|") && line.contains("--") && line.bytes().all(|b| b" |:-".contains(&b)) {
            continue;
        }
        let mut pictures = Vec::new();
        let words = replace_pictures(line, |_, name| {
            pictures.push(name.to_owned());
            Some(String::new())
        });
        let start = words.trim_start();
        let indent = &words[..words.len() - start.len()];
        let level = start.bytes().take_while(|b| *b == b'#').count();
        if let Some(title) = (1..=6).contains(&level).then(|| start[level..].strip_prefix(' ')).flatten() {
            out.push(Block::Line(level as u8, plain(title)));
        } else if let Some((done, what)) = task(start) {
            out.push(Block::Line(0, format!("{indent}{} {}", if done { "☑" } else { "☐" }, plain(what))));
        } else if let Some(item) = ["- ", "* ", "+ "].iter().find_map(|m| start.strip_prefix(m)) {
            out.push(Block::Line(0, format!("{indent}• {}", plain(item))));
        } else if !start.is_empty() {
            out.push(Block::Line(0, format!("{indent}{}", plain(start))));
        } else if pictures.is_empty() && !matches!(out.last(), None | Some(Block::Gap)) {
            out.push(Block::Gap);
        }
        out.extend(pictures.into_iter().map(Block::Picture));
    }
    while out.last() == Some(&Block::Gap) {
        out.pop();
    }
    out
}

/// The words of a line, without signs for bold text, links and so on.
fn plain(line: &str) -> String {
    let mut out = String::new();
    let mut rest = line.trim_end();
    while let Some(c) = rest.chars().next() {
        if let Some(mark) = ["**", "__", "~~", "=="].iter().find(|m| rest.starts_with(**m)) {
            rest = &rest[mark.len()..];
        } else if let Some((inner, after)) = rest.strip_prefix("[[").and_then(|r| r.split_once("]]")) {
            out += inner.split('|').next_back().unwrap_or(inner);
            rest = after;
        } else if let Some((words, after)) = rest.strip_prefix('[').and_then(|r| r.split_once("](")).filter(|w| !w.0.contains('[')) {
            out += words;
            rest = after.split_once(')').map_or("", |a| a.1);
        } else if c == '\\' && rest[1..].starts_with(|c: char| c.is_ascii_punctuation()) {
            out += &rest[1..2];
            rest = &rest[2..];
        } else {
            if c != '`' {
                out.push(c);
            }
            rest = &rest[c.len_utf8()..];
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(list: &[&str]) -> Vec<String> {
        list.iter().map(|w| w.to_string()).collect()
    }

    #[test]
    fn reads_the_information_at_the_top() {
        let (f, body) = front("---\ntitle: 'It''s: mine'\ntags:\n  - garden\n  - \"花園\"\ndate: 2026-01-02\naliases: [a, b]\n---\n\nText");
        assert_eq!((&*f.title, f.tags, &*f.created, f.page), ("It's: mine", words(&["garden", "花園"]), "2026-01-02", None));
        assert_eq!(body, "\nText");
        assert_eq!(front("---\ntags: [x, \"y z\"]\n---\n").0.tags, words(&["x", "y z"]));
        // A rule is not such a block, and neither is one without an end.
        for text in ["---\nJust words\n---\nmore", "---\na: b\n", "a\n---\nb\n---\n"] {
            assert_eq!(front(text), (Front::default(), text));
        }
    }

    #[test]
    fn knows_its_own_notes() {
        let page = |text| front(text).0.page;
        assert_eq!(page("---\nnotebook: \"A01 Garden\"\npage: \"A01-12b\"\n---\n"), Some("A01-12b".into()));
        assert_eq!(page("---\nnotebook: Garden\npage: 12\n---\n"), None);
    }

    #[test]
    fn finds_pictures_but_not_in_code() {
        let mut seen = Vec::new();
        let text = "a ![x](my%20pic.png) ![[花 (1).JPG|300]] `![n](no.png)`\n```\n![n](no.png)\n```\n\\![n](https://a.b/c.png) ![[Other note]] <img src=\"r/z.webp\" width=\"3\"/>![q](a(1).png \"T\")";
        let new = map_pictures(text, |name| {
            seen.push(name.to_owned());
            (name != "r/z.webp").then(|| "N".into())
        });
        assert_eq!(seen, ["my pic.png", "花 (1).JPG", "r/z.webp", "a(1).png"]);
        assert_eq!(new, "a ![x](N) ![](N) `![n](no.png)`\n```\n![n](no.png)\n```\n\\![n](https://a.b/c.png) ![[Other note]] <img src=\"r/z.webp\" width=\"3\"/>![q](N)");
    }

    #[test]
    fn a_digest_has_what_the_author_wrote() {
        let text = "#home #2026 a#b\n- [ ] buy **oil**\n- [x] done\n1. [ ] 買紙\n```\n- [ ] code #no\n```\n# Title";
        assert_eq!(tags(text), ["home"]);
        assert_eq!(digest("T", vec![], text).todos, ["buy oil", "買紙"]);
    }

    #[test]
    fn plain_text_has_no_signs() {
        let line = |level, text: &str| Block::Line(level, text.into());
        assert_eq!(
            blocks("# A **b**\n\n\n- [ ] go\n  - [[Note|here]] and [web](http://x)\n![a](b.png)\n`x_y` \\* 花\n\n"),
            [line(1, "A b"), Block::Gap, line(0, "☐ go"), line(0, "  • here and web"), Block::Picture("b.png".into()), line(0, "x_y * 花")]
        );
    }
}
