//! The queue of covers to paint, and those that are done. Each cover is up to
//! three files in the folder: `ID.json`, `ID-cover.jpg` and `ID-banner.jpg`.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use image::{DynamicImage, RgbImage};
use inkognize::{
    imaging,
    paint::{self, Comfy, Setup, Trouble},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::workflow::{self, Found};

const MOST_WAITING: usize = 200;

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub comfy_url: String,
    pub ollama_url: String,
    /// Let Ollama finish first: both need the graphics card.
    pub wait: bool,
    /// Give the graphics memory back when nothing is left to paint.
    pub free: bool,
    /// How the form was filled in last. Only the page knows its parts.
    pub form: Value,
}

impl Default for Settings {
    fn default() -> Self {
        Self { comfy_url: paint::DEFAULT_URL.into(), ollama_url: "http://127.0.0.1:11434".into(), wait: true, free: true, form: Value::Null }
    }
}

/// One cover to paint, and everything needed to paint it again.
#[derive(Clone, Serialize, Deserialize)]
pub struct Order {
    idea: String,
    #[serde(default)]
    style: String,
    /// Added to the words for each picture, only for the cover, only for the banner.
    #[serde(default)]
    ending: String,
    #[serde(default)]
    calm: String,
    #[serde(default)]
    banner_ending: String,
    cover: [u32; 2],
    banner: Option<[u32; 2]>,
    seed: u32,
    /// Models to use, or the name of an own workflow.
    setup: Option<Setup>,
    workflow: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Part {
    Both,
    Banner,
}

#[derive(Clone, Serialize)]
struct Job {
    id: u64,
    order: Order,
    part: Part,
    /// waiting, ollama (waits for it), cover, banner or failed
    state: &'static str,
    /// The cover a banner is for.
    target: Option<u64>,
    error: Option<&'static str>,
    detail: String,
}

#[derive(Serialize, Deserialize)]
struct Made {
    order: Order,
    /// Seconds since 1970.
    made: u64,
}

pub struct Shop {
    dir: PathBuf,
    settings: Mutex<Settings>,
    jobs: Mutex<Vec<Job>>,
    last_id: Mutex<u64>,
}

fn now() -> Duration {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default()
}

/// Write completely or not at all.
fn write(path: &Path, bytes: &[u8]) -> Result<(), &'static str> {
    let part = path.with_extension("part");
    fs::write(&part, bytes).and_then(|()| fs::rename(&part, path)).map_err(|e| {
        eprintln!("{}: {e}", path.display());
        "disk"
    })
}

fn read<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

impl Order {
    fn check(&mut self, workflows: &[String]) -> Result<(), &'static str> {
        self.idea = self.idea.trim().trim_end_matches(['.', '。']).to_owned();
        let size_ok = |s: &[u32; 2]| s.iter().all(|v| (256..=2048).contains(v));
        if self.idea.is_empty() || [&self.idea, &self.style, &self.ending, &self.calm, &self.banner_ending].iter().any(|t| t.len() > 8000) {
            return Err("no_idea");
        }
        if !size_ok(&self.cover) || self.banner.as_ref().is_some_and(|b| !size_ok(b)) {
            return Err("size");
        }
        // Models work on blocks of 16 dots.
        for side in self.cover.iter_mut().chain(self.banner.iter_mut().flatten()) {
            *side = *side / 16 * 16;
        }
        match (&self.workflow, &self.setup) {
            (Some(name), _) if workflows.contains(name) => Ok(()),
            (Some(_), _) => Err("no_workflow"),
            (None, Some(setup)) if (1..=100).contains(&setup.steps) => Ok(()),
            _ => Err("no_model"),
        }
    }

    fn words(&self, part: Part) -> String {
        let own = if part == Part::Banner { &self.banner_ending } else { &self.calm };
        let parts = [&self.idea, &self.style, own, &self.ending].into_iter().map(|p| p.trim()).filter(|p| !p.is_empty());
        parts.map(|p| if p.ends_with(['.', '。', '!', '?']) { p.to_owned() } else { format!("{p}.") }).collect::<Vec<_>>().join(" ")
    }
}

impl Shop {
    pub fn open(dir: PathBuf) -> Result<Self, String> {
        fs::create_dir_all(dir.join("workflows")).map_err(|e| format!("{}: {e}", dir.display()))?;
        let settings = read(&dir.join("settings.json")).unwrap_or_default();
        Ok(Self { dir, settings: Mutex::new(settings), jobs: Mutex::default(), last_id: Mutex::default() })
    }

    pub fn settings(&self) -> Settings {
        self.settings.lock().unwrap().clone()
    }

    pub fn change_settings(&self, mut new: Settings) -> Result<(), &'static str> {
        for url in [&mut new.comfy_url, &mut new.ollama_url] {
            *url = url.trim().trim_end_matches('/').to_owned();
            if !(url.starts_with("http://") || url.starts_with("https://")) {
                return Err("bad_address");
            }
        }
        write(&self.dir.join("settings.json"), &serde_json::to_vec_pretty(&new).map_err(|_| "disk")?)?;
        *self.settings.lock().unwrap() = new;
        Ok(())
    }

    fn jobs(&self) -> MutexGuard<'_, Vec<Job>> {
        self.jobs.lock().unwrap()
    }

    /// Also tells the time a cover was ordered, so they stay in order.
    fn new_id(&self) -> u64 {
        let mut last = self.last_id.lock().unwrap();
        *last = (now().as_millis() as u64).max(*last + 1);
        *last
    }

    fn file(&self, id: u64, end: &str) -> PathBuf {
        self.dir.join(format!("{id}{end}"))
    }

    pub fn state(&self) -> Value {
        let mut covers: Vec<(u64, Value)> = Vec::new();
        for entry in fs::read_dir(&self.dir).into_iter().flatten().flatten() {
            let path = entry.path();
            let id = path.file_name().and_then(|n| n.to_str()?.strip_suffix(".json")?.parse::<u64>().ok());
            if let Some(id) = id
                && let Some(made) = read::<Made>(&path)
            {
                // Changes when the banner is painted again.
                let banner = fs::metadata(self.file(id, "-banner.jpg")).and_then(|m| m.modified()).ok();
                let banner = banner.map(|t| t.duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64);
                covers.push((id, json!({ "id": id, "order": made.order, "made": made.made, "banner": banner })));
            }
        }
        covers.sort_by_key(|c| std::cmp::Reverse(c.0));
        let folder = fs::canonicalize(&self.dir).unwrap_or(self.dir.clone()).display().to_string();
        json!({
            "settings": self.settings(),
            "jobs": *self.jobs(),
            "covers": covers.into_iter().map(|c| c.1).collect::<Vec<_>>(),
            "workflows": self.workflows(),
            "folder": folder.trim_start_matches(r"\\?\"),
        })
    }

    // ---- workflows ----

    fn workflows(&self) -> Vec<String> {
        let files = fs::read_dir(self.dir.join("workflows")).into_iter().flatten().flatten();
        let mut names: Vec<_> = files.filter_map(|f| Some(f.file_name().to_str()?.strip_suffix(".json")?.to_owned())).collect();
        names.sort();
        names
    }

    fn workflow_file(&self, name: &str) -> Result<PathBuf, &'static str> {
        let good = |c: char| c.is_alphanumeric() || " -_()".contains(c);
        if name.trim().is_empty() || name.len() > 120 || !name.chars().all(good) {
            return Err("workflow_name");
        }
        Ok(self.dir.join("workflows").join(format!("{name}.json")))
    }

    pub fn add_workflow(&self, name: &str, bytes: &[u8]) -> Result<Found, &'static str> {
        let path = self.workflow_file(name)?;
        let value: Value = serde_json::from_slice(bytes).map_err(|_| "workflow_format")?;
        let (_, found) = workflow::fill(&value, "", paint::COVER, 1)?;
        write(&path, bytes)?;
        Ok(found)
    }

    pub fn delete_workflow(&self, name: &str) -> Result<(), &'static str> {
        fs::remove_file(self.workflow_file(name)?).map_err(|_| "no_workflow")
    }

    // ---- the queue ----

    pub fn add(&self, mut orders: Vec<Order>) -> Result<(), &'static str> {
        let workflows = self.workflows();
        orders.iter_mut().try_for_each(|o| o.check(&workflows))?;
        if self.jobs().len() + orders.len() > MOST_WAITING {
            return Err("too_many");
        }
        for order in orders {
            self.push(order, Part::Both, None);
        }
        Ok(())
    }

    fn push(&self, order: Order, part: Part, target: Option<u64>) {
        let job = Job { id: self.new_id(), order, part, state: "waiting", target, error: None, detail: String::new() };
        self.jobs().push(job);
    }

    /// Paint with the same words, but another seed: a new cover, or only a new banner.
    pub fn again(&self, id: u64, part: Part) -> Result<(), &'static str> {
        let mut order = read::<Made>(&self.file(id, ".json")).ok_or("not_found")?.order;
        order.seed = order.seed.wrapping_mul(1_664_525).wrapping_add(now().subsec_nanos());
        let target = (part == Part::Banner).then_some(id);
        if target.is_some() {
            order.banner.get_or_insert(paint::BANNER);
        }
        self.push(order, part, target);
        Ok(())
    }

    /// Take a job out of the queue. The one being painted is stopped.
    pub fn drop_job(&self, id: u64) {
        self.jobs().retain(|j| j.id != id);
    }

    /// Try a job again that failed. A cover that was done already is kept.
    pub fn retry(&self, id: u64) {
        let has_cover = self.file(id, ".json").exists();
        if let Some(job) = self.jobs().iter_mut().find(|j| j.id == id && j.state == "failed") {
            (job.state, job.error, job.detail) = ("waiting", None, String::new());
            if has_cover {
                (job.part, job.target) = (Part::Banner, Some(id));
            }
        }
    }

    pub fn delete(&self, id: u64) -> Option<()> {
        fs::remove_file(self.file(id, ".json")).ok()?;
        for end in ["-cover.jpg", "-banner.jpg"] {
            let _ = fs::remove_file(self.file(id, end));
        }
        Some(())
    }

    pub fn picture(&self, name: &str) -> Option<Vec<u8>> {
        let id = name.strip_suffix("-cover.jpg").or(name.strip_suffix("-banner.jpg"))?;
        id.parse::<u64>().ok()?;
        fs::read(self.dir.join(name)).ok()
    }

    /// Paint for as long as the program runs.
    pub fn work(&self) {
        let mut used: Option<Comfy> = None;
        loop {
            let next = self.jobs().iter().find(|j| j.state == "waiting" || j.state == "ollama").cloned();
            let settings = self.settings();
            if let Some(job) = &next
                && settings.wait
                && ollama_works(&settings.ollama_url)
            {
                self.set(job.id, "ollama");
                // Not to stand in its way meanwhile.
                if let Some(comfy) = used.take() {
                    comfy.free();
                }
                std::thread::sleep(Duration::from_secs(3));
                continue;
            }
            let Some(job) = next else {
                if let Some(comfy) = used.take()
                    && settings.free
                {
                    comfy.free();
                }
                std::thread::sleep(Duration::from_millis(300));
                continue;
            };
            let comfy = used.insert(Comfy::new(&settings.comfy_url));
            let result = self.paint(&job, comfy);
            let mut jobs = self.jobs();
            match result {
                Err(trouble) if trouble.key != "stopped" => {
                    if let Some(job) = jobs.iter_mut().find(|j| j.id == job.id) {
                        (job.state, job.error, job.detail) = ("failed", Some(trouble.key), trouble.detail);
                    }
                }
                _ => jobs.retain(|j| j.id != job.id),
            }
        }
    }

    fn set(&self, id: u64, state: &'static str) {
        if let Some(job) = self.jobs().iter_mut().find(|j| j.id == id) {
            job.state = state;
        }
    }

    fn paint(&self, job: &Job, comfy: &Comfy) -> Result<(), Trouble> {
        let order = &job.order;
        let own: Option<Value> = match &order.workflow {
            Some(name) => Some(read(&self.workflow_file(name)?).ok_or("no_workflow")?),
            None => None,
        };
        let stopped = || !self.jobs().iter().any(|j| j.id == job.id);
        let picture = |part: Part, size: [u32; 2]| -> Result<RgbImage, Trouble> {
            self.set(job.id, if part == Part::Banner { "banner" } else { "cover" });
            let words = order.words(part);
            let nodes = match (&own, &order.setup) {
                (Some(own), _) => workflow::fill(own, &words, size, order.seed)?.0,
                (None, Some(setup)) => paint::nodes(setup, &words, size, order.seed),
                _ => return Err("no_model".into()),
            };
            comfy.run(&nodes, &stopped)
        };
        let save = |id: u64, end: &str, image: RgbImage| write(&self.file(id, end), &imaging::jpeg(&DynamicImage::ImageRgb8(image), 92));
        let id = job.target.unwrap_or(job.id);
        if job.part == Part::Both {
            save(id, "-cover.jpg", picture(Part::Both, order.cover)?)?;
            let made = Made { order: order.clone(), made: now().as_secs() };
            write(&self.file(id, ".json"), &serde_json::to_vec_pretty(&made).map_err(|_| "disk")?)?;
        }
        if let Some(size) = order.banner {
            let image = picture(Part::Banner, size)?;
            // The cover may have been deleted meanwhile.
            if self.file(id, ".json").exists() {
                save(id, "-banner.jpg", image)?;
            }
        }
        Ok(())
    }
}

/// Whether Ollama holds a model in memory.
fn ollama_works(url: &str) -> bool {
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(3))).build().into();
    let answer = agent.get(format!("{url}/api/ps")).call().and_then(|mut r| r.body_mut().read_json::<Value>());
    answer.is_ok_and(|a| a["models"].as_array().is_some_and(|m| !m.is_empty()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn order(idea: &str) -> Order {
        serde_json::from_value(json!({
            "idea": idea, "style": "Gouache", "ending": "No text.", "calm": "Calm above.", "banner_ending": "A frieze.",
            "cover": [840, 1312], "banner": [1600, 400], "seed": 4, "workflow": "mine"
        }))
        .unwrap()
    }

    #[test]
    fn covers_are_kept_listed_and_deleted() {
        let dir = std::env::temp_dir().join(format!("covers-{}", std::process::id()));
        let shop = Shop::open(dir.clone()).unwrap();
        assert_eq!(shop.add(vec![order("Koi")]), Err("no_workflow"));
        assert!(shop.add_workflow("..\\mine", b"{}").is_err());
        let own = br#"{"1":{"class_type":"KSampler","inputs":{"seed":1,"positive":["2",0]}},"2":{"class_type":"T","inputs":{"text":""}}}"#;
        shop.add_workflow("mine", own).unwrap();
        assert_eq!(shop.add(vec![order(" ")]), Err("no_idea"));
        shop.add(vec![order("Koi."), order("Cats")]).unwrap();
        let job = shop.jobs()[0].clone();
        assert_eq!(job.order.cover, [832, 1312]);
        assert_eq!(job.order.words(Part::Both), "Koi. Gouache. Calm above. No text.");
        assert_eq!(job.order.words(Part::Banner), "Koi. Gouache. A frieze. No text.");
        shop.drop_job(job.id);
        assert_eq!(shop.jobs().len(), 1);
        let left = shop.jobs()[0].id;
        shop.set(left, "failed");
        shop.retry(left);
        assert!(shop.jobs()[0].state == "waiting" && shop.jobs()[0].part == Part::Both);

        let made = Made { order: job.order, made: 1 };
        write(&shop.file(9, ".json"), &serde_json::to_vec(&made).unwrap()).unwrap();
        write(&shop.file(9, "-cover.jpg"), b"x").unwrap();
        assert_eq!(shop.state()["covers"][0]["id"], 9);
        assert_eq!(shop.picture("9-cover.jpg").as_deref(), Some(&b"x"[..]));
        assert!(shop.picture("settings.json").is_none() && shop.picture("../9-cover.jpg").is_none());
        shop.again(9, Part::Banner).unwrap();
        assert_eq!(shop.jobs()[1].target, Some(9));
        assert_ne!(shop.jobs()[1].order.seed, 4);
        shop.delete(9).unwrap();
        assert!(shop.picture("9-cover.jpg").is_none() && shop.delete(9).is_none());
        fs::remove_dir_all(dir).unwrap();
    }
}
