//! What a page is about: title, summary, keywords, names, dates and to-dos.

use serde::{Deserialize, Serialize};

use crate::{
    code::PageCode,
    search::{Query, only_other_form},
};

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

fn chinese(c: char) -> bool {
    ('\u{3400}'..='\u{9fff}').contains(&c)
}

pub fn has_chinese(text: &str) -> bool {
    text.contains(chinese)
}

/// Frequent characters that only simplified Chinese has.
const SIMPLIFIED: &str = "们这为说时对过习问题开关买卖贵书话钱张态产质纸颜绿蓝红语读写议讨论计检单词级组给结约续线图场宠导师归当录恋执扩报择换损摇数断显术杂权来枪标树欢残汇没浅测浓润湾满热爱牵独环现玛疗监盘码积称稳穷竞简紧练终绍绘络绩绪维综缓编缘缩罗罚职聪肤肿脑脸节获营萧虑虽裤览观规觉订认识证评诉诊试诚该详误请诸课谁调谈谢谱账货购贴费资赛赵软轻载较辆辑进远违连迟选逻遗郑释针钥铅铰锁错键镜闭闲闹阅队阴阶陆陈难静韩顶项顺须顾预领频额饭饮饰饱馆驾验骑鲜鸡龄";

/// Whether a text uses a language or script that its page doesn't.
fn is_translated(text: &str, page: &str) -> bool {
    (has_chinese(text) && !has_chinese(page)) || text.chars().any(|c| SIMPLIFIED.contains(c) && !page.contains(c) || only_other_form(c, page))
}

/// Whether more of a text is Chinese than not, counting words.
pub fn is_chinese(text: &str) -> bool {
    // About two characters make a word.
    let characters = text.chars().filter(|&c| chinese(c)).count();
    let words = text.split(|c: char| !c.is_alphabetic() || chinese(c)).filter(|w| w.len() > 1).count();
    characters / 2 > words
}

impl Digest {
    /// Keep only what the page really says. Models invent names and tasks.
    pub fn grounded(mut self, page: &str) -> Self {
        for (list, most) in [(&mut self.keywords, 8), (&mut self.names, 12), (&mut self.dates, 12), (&mut self.todos, 20)] {
            list.retain(|item| {
                let words = Query::new(item);
                !words.is_empty() && words.find(page, "", false).is_some() && !is_translated(item, page)
            });
            tidy(list, most);
        }
        self.title = short(&self.title, 80);
        if PageCode::read(&self.title).is_some() {
            self.title.clear();
        }
        self.summary = short(&self.summary, 400);
        // Nothing is better than a translation nobody asked for.
        for text in [&mut self.title, &mut self.summary] {
            if is_translated(text, page) {
                text.clear();
            }
        }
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

    #[test]
    fn translations_are_dropped() {
        let digest = |title: &str| Digest { title: title.into(), summary: title.into(), ..Digest::default() };
        let kept = |title: &str, page: &str| digest(title).grounded(page) == digest(title);
        assert!(kept("Weekly tasks", "Call the landlord"));
        assert!(!kept("漏水問題", "Call the landlord"));
        assert!(!kept("与Karen开会", "Meeting with Karen 星期四"));
        assert!(kept("Meeting 星期四", "Meeting with Karen 星期四"));
        assert!(kept("灣仔睇鋪位", "今日去咗灣仔睇鋪位"));
        // Someone who writes simplified characters keeps them.
        assert!(kept("开会", "今天开会"));
    }
}
