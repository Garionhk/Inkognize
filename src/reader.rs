//! Reads page codes and handwriting with a vision model.

use std::time::Duration;

use base64::{Engine, engine::general_purpose::STANDARD as B64};
use image::RgbImage;
use serde_json::{Value, json};

use crate::{
    code::PageCode,
    decide::CodeRead,
    digest::{self, Digest},
    imaging::{self, Corner},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadError {
    /// Ollama is there, but works for another program.
    Busy,
    /// Nobody answers at that address.
    Away(String),
    /// Ollama answered, but not with a result.
    Failed(String),
}

impl From<ureq::Error> for ReadError {
    fn from(e: ureq::Error) -> Self {
        match e {
            ureq::Error::Timeout(ureq::Timeout::Connect | ureq::Timeout::Resolve)
            | ureq::Error::Io(_)
            | ureq::Error::ConnectionFailed
            | ureq::Error::HostNotFound => Self::Away(e.to_string()),
            ureq::Error::Timeout(_) | ureq::Error::StatusCode(503) => Self::Busy,
            e => Self::Failed(e.to_string()),
        }
    }
}

pub struct Ollama {
    agent: ureq::Agent,
    url: String,
    model: String,
}

// The prompts contain no sample code: a model may repeat it as an answer.
const ASK_BOX: &str = "This is a photo of a small hand-drawn box in the corner of a notebook page. \
Transcribe exactly the characters written inside the box, including any dash. \
If you can't read it, answer with an empty string.";
const ASK_STRIP: &str = "This is the top edge of a notebook page. In its left or right corner there may be a \
short label: one capital letter, two digits, then optionally a dash and a page number. \
Transcribe only that label. If there is no such label, answer with an empty string.";

const ASK_PAGE: &str = "This is a scanned page from a personal notebook. Transcribe everything written on it, \
exactly as written, from top to bottom, one line of writing per line of text.\n\
Include handwriting and printed text, notes in the margins, tables, lists, numbers, dates, formulas, \
and the words and measurements inside or beside drawings. Write each table row on one line, with | between the cells.\n\
Keep the original language and script: keep Traditional Chinese as Traditional Chinese. \
Do not translate, correct, explain, describe drawings or add anything.\n\
Write [?] in place of a word you can't read. If the page has no writing, answer with an empty message.";

const ASK_DIGEST: &str = "Below is the text of one page from a personal notebook, read from handwriting, so it may \
contain mistakes. Describe it for the owner's index. Use only what the page says; leave out what isn't there.\n\
title: a few words that name the main topic. Not a page code.\n\
summary: one or two short sentences.\n\
keywords: up to 8 important words, copied from the page.\n\
names: people and companies on the page.\n\
dates: dates and days, copied as written.\n\
todos: tasks the owner still has to do, copied from the page.\n";

impl Ollama {
    pub fn new(url: &str, model: &str) -> Self {
        let agent = ureq::Agent::config_builder()
            .timeout_connect(Some(Duration::from_secs(5)))
            // The first call may have to load the model. For one that hardly fits
            // in memory that takes minutes, and giving up would start it again.
            .timeout_global(Some(Duration::from_secs(900)))
            .build()
            .into();
        Self { agent, url: url.trim_end_matches('/').into(), model: model.into() }
    }

    /// Models that can look at pictures.
    pub fn vision_models(&self) -> Result<Vec<String>, String> {
        let list: Value = self
            .agent
            .get(format!("{}/api/tags", self.url))
            .config()
            .timeout_global(Some(Duration::from_secs(8)))
            .build()
            .call()
            .and_then(|mut r| r.body_mut().read_json())
            .map_err(|e| e.to_string())?;
        let models = list["models"].as_array().cloned().unwrap_or_default();
        let sees = |m: &Value| match m["capabilities"].as_array() {
            Some(list) => list.iter().any(|c| c == "vision") && list.iter().any(|c| c == "completion"),
            None => true, // Older Ollama doesn't say.
        };
        Ok(models.iter().filter(|m| sees(m)).filter_map(|m| Some(m["name"].as_str()?.to_owned())).collect())
    }

    pub fn model(&self) -> &str {
        &self.model
    }

    /// Ask about one picture. `format` is a JSON schema, or null for plain text.
    fn ask(&self, prompt: &str, jpeg: Option<&[u8]>, format: Value, context: u32, longest: u32) -> Result<Value, ReadError> {
        let mut body = json!({
            "model": self.model,
            "messages": [{ "role": "user", "content": prompt }],
            "stream": false,
            // Copying needs no reasoning, which takes long and uses up the answer's length.
            "think": false,
            "options": { "temperature": 0, "num_ctx": context, "num_predict": longest },
            // Only a safety net. `unload` frees the memory as soon as work is done.
            "keep_alive": "1m"
        });
        if let Some(jpeg) = jpeg {
            body["messages"][0]["images"] = json!([B64.encode(jpeg)]);
        }
        if !format.is_null() {
            body["format"] = format;
        }
        let reply: Value = self
            .agent
            .post(format!("{}/api/chat", self.url))
            .send_json(body)
            .and_then(|mut r| r.body_mut().read_json())?;
        if !reply["message"]["content"].is_string() {
            return Err(ReadError::Failed("unexpected answer".into()));
        }
        Ok(reply)
    }

    /// Read all the writing on a cleaned page. Empty if there is none.
    pub fn read_page(&self, jpeg: &[u8]) -> Result<String, ReadError> {
        let reply = self.ask(ASK_PAGE, Some(jpeg), Value::Null, 8192, 3000)?;
        Ok(tidy(reply["message"]["content"].as_str().unwrap_or_default(), reply["done_reason"] == "length"))
    }

    /// Say what a page is about.
    pub fn sum_up(&self, text: &str) -> Result<Digest, ReadError> {
        let list = json!({ "type": "array", "items": { "type": "string" }, "maxItems": 20 });
        let schema = json!({
            "type": "object",
            "properties": {
                "title": { "type": "string" }, "summary": { "type": "string" },
                "keywords": list, "names": list, "dates": list, "todos": list
            },
            "required": ["title", "summary", "keywords", "names", "dates", "todos"]
        });
        let open = digest::open_text(text);
        if open.is_empty() {
            return Ok(Digest::default());
        }
        let start: String = open.chars().take(5000).collect();
        // Small models translate the page if they get more rules than they need.
        let language = if digest::is_chinese(&open) {
            "title 和 summary 用繁體中文書寫，切勿使用簡體字。沿用原文的字詞：粵語保持粵語，不要改寫成書面語；英文字詞保持英文，不要翻譯。"
        } else if digest::has_chinese(&open) {
            "Write the title and summary in English. Don't translate Chinese names, dates and words: copy them in Chinese characters."
        } else {
            "Write the title and summary in English."
        };
        let prompt = format!("{ASK_DIGEST}{language}\n\nThe page:\n{start}\n\n{language}");
        let reply = self.ask(&prompt, None, schema, 8192, 1000)?;
        let answer = reply["message"]["content"].as_str().unwrap_or_default();
        // An invalid answer counts as an empty one. It wouldn't get better.
        Ok(serde_json::from_str::<Digest>(answer).unwrap_or_default().grounded(&open))
    }

    fn transcribe(&self, prompt: &str, jpeg: &[u8]) -> Result<String, ReadError> {
        let schema = json!({
            "type": "object",
            "properties": { "text": { "type": "string" } },
            "required": ["text"]
        });
        let reply = self.ask(prompt, Some(jpeg), schema, 4096, 60)?;
        let content = reply["message"]["content"].as_str().unwrap_or_default();
        // An answer that isn't valid is an unreadable code, not a failure.
        let answer: Value = serde_json::from_str(content).unwrap_or_default();
        Ok(answer["text"].as_str().unwrap_or_default().to_owned())
    }

    /// Free the graphics memory now, so other programs can load their models.
    pub fn unload(&self) -> Result<(), String> {
        self.agent
            .post(format!("{}/api/generate", self.url))
            .config()
            .timeout_global(Some(Duration::from_secs(15)))
            .build()
            .send_json(json!({ "model": self.model, "keep_alive": 0 }))
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    /// Read the code on an untrimmed page.
    pub fn read_code(&self, page: &RgbImage, corners: &[Corner]) -> Result<CodeRead, ReadError> {
        let boxes = imaging::find_boxes(page, corners);
        let mut readings: Vec<Option<PageCode>> = Vec::new();
        for found in &boxes {
            // Two different crops: a guess rarely comes out the same twice.
            let tight = PageCode::read(&self.transcribe(ASK_BOX, &found.tight)?);
            let wide = PageCode::read(&self.transcribe(ASK_BOX, &found.wide)?);
            if tight.is_some() || wide.is_some() {
                readings.extend([tight, wide]);
            }
        }
        if readings.is_empty() {
            let strip = self.transcribe(ASK_STRIP, &imaging::top_strip(page))?;
            readings.extend(PageCode::read(&strip).map(Some));
        }
        let mut codes: Vec<String> = Vec::new();
        for code in readings.iter().flatten().map(|c| c.to_string()) {
            if !codes.contains(&code) {
                codes.push(code);
            }
        }
        Ok(CodeRead {
            clear: readings.len() >= 2 && codes.len() == 1 && readings.iter().all(Option::is_some),
            boxed: !boxes.is_empty(),
            codes,
        })
    }
}

/// Remove what isn't from the page. Models sometimes wrap their answer, answer
/// an empty page with a lone sign, or repeat one line until they are stopped.
fn tidy(answer: &str, cut_off: bool) -> String {
    let mut lines: Vec<&str> = answer.trim().lines().map(str::trim_end).collect();
    lines.retain(|l| !l.starts_with("```"));
    if cut_off {
        // The last line is incomplete. Before it, keep one of the repeated ones.
        lines.pop();
        while lines.len() >= 2 && lines[lines.len() - 1] == lines[lines.len() - 2] {
            lines.pop();
        }
    }
    let text = lines.join("\n").trim().to_owned();
    if text.chars().any(char::is_alphanumeric) { text } else { String::new() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_closed_ollama_is_away_and_an_error_is_not() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let ollama = Ollama::new(&format!("http://{}", listener.local_addr().unwrap()), "m");
        let server = std::thread::spawn(move || {
            for status in ["404 Not Found", "503 Service Unavailable"] {
                let mut stream = listener.accept().unwrap().0;
                // All of the request. Hanging up earlier would look like a lost connection.
                stream.set_read_timeout(Some(Duration::from_millis(300))).unwrap();
                while stream.read(&mut [0; 4096]).is_ok_and(|n| n > 0) {}
                write!(stream, "HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
            }
        });
        assert!(matches!(ollama.sum_up("buy ink"), Err(ReadError::Failed(_))));
        assert_eq!(ollama.sum_up("buy ink"), Err(ReadError::Busy));
        server.join().unwrap(); // Closes the port.
        assert!(matches!(ollama.sum_up("buy ink"), Err(ReadError::Away(_))));
    }

    #[test]
    fn answers_are_tidied() {
        assert_eq!(tidy("```\nbuy ink\n買紙\n```", false), "buy ink\n買紙");
        assert_eq!(tidy("?", false), "");
        assert_eq!(tidy("[?]", false), "");
        // Repeated on the page itself.
        assert_eq!(tidy("a\na", false), "a\na");
        assert_eq!(tidy("start\nloop\nloop\nloop\nlo", true), "start\nloop");
    }
}
