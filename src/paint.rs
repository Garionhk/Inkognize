//! Paints covers with ComfyUI, a program on this computer. The app works
//! without it.
//!
//! Nothing is left behind there: pictures are only made for a preview, and the
//! entry with the description is removed.

use std::time::{Duration, Instant};

use image::RgbImage;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::imaging;

pub const DEFAULT_URL: &str = "http://127.0.0.1:8188";

/// Longest wait for one picture. The models may have to be loaded first.
const PATIENCE: Duration = Duration::from_secs(600);

/// Why there is no picture: a key the UI translates.
pub type Problem = &'static str;

/// What went wrong, with ComfyUI's own words if it gave any.
#[derive(Debug)]
pub struct Trouble {
    pub key: Problem,
    pub detail: String,
}

impl From<Problem> for Trouble {
    fn from(key: Problem) -> Self {
        Self { key, detail: String::new() }
    }
}

/// Models that belong together. The first name marks the best file.
struct Recipe {
    name: &'static str,
    unet: &'static [&'static str],
    clip: &'static [&'static str],
    kind: &'static str,
    vae: &'static [&'static str],
    latent: &'static str,
    sampler: &'static str,
}

/// The best first.
const RECIPES: [Recipe; 4] = [
    Recipe {
        name: "Krea 2",
        unet: &["krea2_turbo", "krea2"],
        clip: &["qwen3vl_4b"],
        kind: "krea2",
        vae: &["qwen_image_vae"],
        latent: "EmptySD3LatentImage",
        sampler: "euler",
    },
    Recipe {
        name: "Z-Image",
        unet: &["z_image_turbo", "z_image", "zimage"],
        clip: &["qwen_3_4b"],
        kind: "lumina2",
        vae: &["ultraflux", "ae.safetensors", "flux_vae"],
        latent: "EmptySD3LatentImage",
        sampler: "res_multistep",
    },
    Recipe {
        name: "Flux 3 Klein",
        unet: &["flux3_image_klein_sd", "flux3"],
        clip: &["qwen3vl_4b"],
        kind: "flux3",
        vae: &["flux2-vae", "flux2_vae"],
        latent: "EmptyFlux2LatentImage",
        sampler: "euler",
    },
    Recipe {
        name: "Qwen Image 2.1",
        unet: &["qwen_image_2.1_turbo", "qwen_image_2.1", "qwen-image-2.1"],
        clip: &["qwen3vl_8b", "qwen_3_vl_8b", "qwen_2.5_vl_7b"],
        kind: "qwen_image",
        vae: &["qwen_image_2.1_vae"],
        latent: "EmptySD3LatentImage",
        sampler: "euler",
    },
];

/// Everything ComfyUI needs to know besides the words, with files named as it writes them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Setup {
    /// The family of the model.
    #[serde(default)]
    pub name: String,
    pub unet: String,
    pub clip: String,
    pub kind: String,
    pub vae: String,
    pub latent: String,
    pub sampler: String,
    pub scheduler: String,
    pub steps: u32,
    pub cfg: f32,
    #[serde(default)]
    pub lora: Option<String>,
    #[serde(default)]
    pub strength: f32,
}

/// What a ComfyUI has to offer.
#[derive(Default, Serialize)]
pub struct Shelf {
    pub unets: Vec<String>,
    pub clips: Vec<String>,
    pub kinds: Vec<String>,
    pub vaes: Vec<String>,
    pub loras: Vec<String>,
    pub samplers: Vec<String>,
    pub schedulers: Vec<String>,
}

impl Recipe {
    fn setup(&self, unet: &str, shelf: &Shelf) -> Option<Setup> {
        if !shelf.kinds.iter().any(|k| k == self.kind) {
            return None;
        }
        let first = |files: &[String], names: &[&str]| names.iter().find_map(|name| pick(files, name, unet));
        // Only the names tell which models were made for few steps.
        let low = unet.to_lowercase();
        let slow = low.contains("base")
            || match self.name {
                "Flux 3 Klein" => !low.contains("_sd_"),
                "Qwen Image 2.1" => !low.contains("turbo"),
                _ => false,
            };
        Some(Setup {
            name: self.name.into(),
            unet: unet.into(),
            clip: first(&shelf.clips, self.clip)?,
            kind: self.kind.into(),
            vae: first(&shelf.vaes, self.vae)?,
            latent: self.latent.into(),
            sampler: self.sampler.into(),
            scheduler: "simple".into(),
            steps: if slow { 30 } else { 8 },
            cfg: if slow { 3.5 } else { 1.0 },
            lora: None,
            strength: 1.0,
        })
    }
}

impl Shelf {
    /// The best setup of these files.
    pub fn best(&self) -> Option<Setup> {
        RECIPES.iter().find_map(|r| r.setup(&pick(&self.unets, r.unet[0], "")?, self))
    }

    /// A setup for each model of a known family, the best families first.
    pub fn setups(&self) -> Vec<Setup> {
        let fits = |r: &Recipe, file: &str| r.unet.iter().any(|name| file.rsplit(['/', '\\']).next().unwrap_or(file).to_lowercase().contains(name));
        RECIPES.iter().flat_map(|r| self.unets.iter().filter(|f| fits(r, f)).filter_map(|f| r.setup(f, self))).collect()
    }
}

/// The upright picture for the cover, and the wide one for the banners.
pub struct Painting {
    pub cover: Vec<u8>,
    pub banner: Vec<u8>,
}

pub struct Comfy {
    agent: ureq::Agent,
    url: String,
}

impl Comfy {
    pub fn new(url: &str) -> Self {
        let agent = ureq::Agent::config_builder()
            .timeout_connect(Some(Duration::from_secs(5)))
            .timeout_global(Some(Duration::from_secs(30)))
            .build()
            .into();
        Self { agent, url: url.trim_end_matches('/').into() }
    }

    fn get(&self, path: &str) -> Result<Value, Problem> {
        self.agent.get(format!("{}/{path}", self.url)).call().and_then(|mut r| r.body_mut().read_json()).map_err(|e| failed(&e))
    }

    fn post(&self, path: &str, body: Value) -> Result<(), Problem> {
        self.agent.post(format!("{}/{path}", self.url)).send_json(body).map(drop).map_err(|e| failed(&e))
    }

    /// The files and choices this ComfyUI has.
    pub fn shelf(&self) -> Result<Shelf, Problem> {
        let node = |name: &str| Ok::<_, Problem>(self.get(&format!("object_info/{name}"))?[name]["input"]["required"].take());
        let (unet, clip, vae) = (node("UNETLoader")?, node("CLIPLoader")?, node("VAELoader")?);
        let (sampler, lora) = (node("KSampler")?, node("LoraLoaderModelOnly")?);
        Ok(Shelf {
            unets: choices(&unet["unet_name"]),
            clips: choices(&clip["clip_name"]),
            kinds: choices(&clip["type"]),
            vaes: choices(&vae["vae_name"]),
            loras: choices(&lora["lora_name"]),
            samplers: choices(&sampler["sampler_name"]),
            schedulers: choices(&sampler["scheduler"]),
        })
    }

    /// What this ComfyUI can paint with.
    pub fn setup(&self) -> Result<Setup, Problem> {
        self.shelf()?.best().ok_or("comfy_models")
    }

    /// Paint both pictures of a cover, as JPEG. The graphics memory is free afterwards.
    pub fn paint(&self, text: &str, seed: u32) -> Result<Painting, Problem> {
        let setup = self.setup()?;
        let one = |text: String, size| {
            let picture = self.run(&nodes(&setup, &text, size, seed), &|| false).map_err(|t| t.key)?;
            Ok(imaging::thumbnail(&picture, 1600))
        };
        let painting = one(format!("{text}. {CALM} {STYLE}"), COVER).and_then(|cover| {
            let banner = one(format!("{text}. {FRIEZE} {STYLE}"), BANNER)?;
            Ok(Painting { cover, banner })
        });
        self.free();
        painting
    }

    /// Give the graphics memory back to other programs.
    pub fn free(&self) {
        if self.post("free", json!({ "unload_models": true, "free_memory": true })).is_err() {
            eprintln!("ComfyUI did not free its memory");
        }
    }

    /// Let ComfyUI work through these nodes, and fetch the picture. `stop` is asked while waiting.
    pub fn run(&self, nodes: &Value, stop: &dyn Fn() -> bool) -> Result<RgbImage, Trouble> {
        let mut answer = self
            .agent
            .post(format!("{}/prompt", self.url))
            .config()
            .http_status_as_error(false)
            .build()
            .send_json(json!({ "prompt": nodes }))
            .map_err(|e| failed(&e))?;
        let good = answer.status().is_success();
        let answer: Value = answer.body_mut().read_json().unwrap_or_default();
        let id = match answer["prompt_id"].as_str() {
            Some(id) if good => id.to_owned(),
            _ => return Err(Trouble { key: "comfy_failed", detail: refusal(&answer) }),
        };
        let result = self.wait(&id, stop);
        let _ = self.post("history", json!({ "delete": [id] }));
        let image = result?;
        let part = |key: &str| image[key].as_str().unwrap_or_default().to_owned();
        let bytes = self
            .agent
            .get(format!("{}/view", self.url))
            .query("filename", part("filename"))
            .query("subfolder", part("subfolder"))
            .query("type", part("type"))
            .call()
            .and_then(|mut r| r.body_mut().with_config().limit(60 << 20).read_to_vec())
            .map_err(|e| failed(&e))?;
        imaging::decode(&bytes).map_err(|_| "comfy_failed".into())
    }

    /// Wait for a picture, and tell where it is.
    fn wait(&self, id: &str, stop: &dyn Fn() -> bool) -> Result<Value, Trouble> {
        let start = Instant::now();
        while start.elapsed() < PATIENCE && !stop() {
            let done = &self.get(&format!("history/{id}"))?[id];
            if !done.is_null() {
                let pictures = done["outputs"].as_object().into_iter().flat_map(|o| o.values());
                let image = pictures.filter_map(|o| o["images"].as_array()?.first()).next_back();
                return image.cloned().ok_or_else(|| {
                    let messages = done["status"]["messages"].as_array().into_iter().flatten();
                    let detail = messages.filter_map(|m| m[1]["exception_message"].as_str()).collect::<Vec<_>>().join(" ");
                    Trouble { key: "comfy_failed", detail }
                });
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        let _ = self.post("queue", json!({ "delete": [id] }));
        let _ = self.post("interrupt", json!({ "prompt_id": id }));
        Err(if stop() { "stopped" } else { "comfy_failed" }.into())
    }
}

/// Why ComfyUI did not accept the nodes. Tells what is wrong with them, not what they say.
fn refusal(answer: &Value) -> String {
    let nodes = answer["node_errors"].as_object().into_iter().flat_map(|o| o.values());
    let errors = nodes.flat_map(|n| n["errors"].as_array().into_iter().flatten().map(|e| {
        let text = |v: &Value| v.as_str().unwrap_or_default().to_owned();
        format!("{}: {} {}", text(&n["class_type"]), text(&e["message"]), text(&e["details"]))
    }));
    let all = errors.collect::<Vec<_>>().join("; ");
    if all.is_empty() { answer["error"]["message"].as_str().unwrap_or_default().into() } else { all }
}

/// The nodes that paint one picture. It is only kept for a preview.
pub fn nodes(setup: &Setup, text: &str, [w, h]: [u32; 2], seed: u32) -> Value {
    let mut nodes = json!({
        "1": { "class_type": "UNETLoader", "inputs": { "unet_name": setup.unet, "weight_dtype": "default" } },
        "2": { "class_type": "CLIPLoader", "inputs": { "clip_name": setup.clip, "type": setup.kind, "device": "default" } },
        "3": { "class_type": "VAELoader", "inputs": { "vae_name": setup.vae } },
        "4": { "class_type": "CLIPTextEncode", "inputs": { "text": text, "clip": ["2", 0] } },
        "5": { "class_type": "CLIPTextEncode", "inputs": { "text": "", "clip": ["2", 0] } },
        "6": { "class_type": setup.latent, "inputs": { "width": w, "height": h, "batch_size": 1 } },
        "7": { "class_type": "KSampler", "inputs": {
            "seed": seed, "steps": setup.steps, "cfg": setup.cfg, "sampler_name": setup.sampler, "scheduler": setup.scheduler,
            "denoise": 1.0, "model": ["1", 0], "positive": ["4", 0], "negative": ["5", 0], "latent_image": ["6", 0]
        } },
        "8": { "class_type": "VAEDecode", "inputs": { "samples": ["7", 0], "vae": ["3", 0] } },
        "9": { "class_type": "PreviewImage", "inputs": { "images": ["8", 0] } }
    });
    if let Some(lora) = &setup.lora {
        nodes["10"] = json!({ "class_type": "LoraLoaderModelOnly", "inputs": {
            "lora_name": lora, "strength_model": setup.strength, "model": ["1", 0]
        } });
        nodes["7"]["inputs"]["model"] = json!(["10", 0]);
    }
    nodes
}

/// The sizes models paint best that have the shape of a cover and of a banner.
pub const COVER: [u32; 2] = [832, 1312];
pub const BANNER: [u32; 2] = [1600, 400];

pub const CALM: &str = "A calm open area in the upper third.";
pub const STYLE: &str = "Flat artwork that fills the whole picture edge to edge, printed look with fine paper grain. \
No text, no letters, no frame, no book, no mockup.";
pub const FRIEZE: &str = "Seen as a long horizontal frieze, the motif runs along the whole width, small and delicate, filling the height.";

/// The description is not logged.
fn failed(e: &ureq::Error) -> Problem {
    match e {
        ureq::Error::StatusCode(code) => {
            eprintln!("ComfyUI answered {code}");
            "comfy_failed"
        }
        _ => "comfy",
    }
}

/// Older and newer ComfyUI list the choices of an input in different ways.
fn choices(input: &Value) -> Vec<String> {
    let list = input[0].as_array().or_else(|| input[1]["options"].as_array());
    list.into_iter().flatten().filter_map(|v| Some(v.as_str()?.to_owned())).collect()
}

/// A file with this in its name. One in the folder of `beside` comes first,
/// then one that is not a variant, then a small one.
fn pick(files: &[String], name: &str, beside: &str) -> Option<String> {
    let folder = |file: &str| file.rfind(['/', '\\']).map(|i| file[..i].to_owned());
    let near = folder(beside);
    let fits = files.iter().filter(|f| f.rsplit(['/', '\\']).next().unwrap_or(f).to_lowercase().contains(name));
    fits.min_by_key(|f| {
        let low = f.to_lowercase();
        let stem = low.rsplit(['/', '\\']).next().unwrap_or(&low).trim_end_matches(".safetensors").to_owned();
        let rest = stem.replace(name, "");
        let variant = rest.split(['_', '-']).any(|part| !["", "int8", "fp8", "fp16", "bf16", "scaled", "convrot"].contains(&part));
        (near.is_some() && folder(f) != near, variant, !(low.contains("int8") || low.contains("fp8")))
    })
    .cloned()
}

#[cfg(test)]
mod tests {
    use std::{
        io::{BufRead, BufReader, Read, Write},
        net::TcpListener,
        sync::{Arc, Mutex},
    };

    use super::*;

    /// A ComfyUI that answers at once. Returns its address and what it was asked.
    fn comfy(unets: Value) -> (String, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let asked = Arc::new(Mutex::new(Vec::new()));
        let log = asked.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let (mut first, mut line, mut size, mut chunked) = (String::new(), String::new(), 0, false);
                reader.read_line(&mut first).unwrap();
                while reader.read_line(&mut line).unwrap() > 2 {
                    if let Some(n) = line.to_lowercase().strip_prefix("content-length:") {
                        size = n.trim().parse().unwrap();
                    }
                    chunked |= line.to_lowercase().starts_with("transfer-encoding: chunked");
                    line.clear();
                }
                let mut body = vec![0; size];
                reader.read_exact(&mut body).unwrap();
                // Or it comes in parts, each after its size.
                while chunked {
                    line.clear();
                    reader.read_line(&mut line).unwrap();
                    let size = usize::from_str_radix(line.trim(), 16).unwrap();
                    let mut part = vec![0; size + 2];
                    reader.read_exact(&mut part).unwrap();
                    body.extend(&part[..size]);
                    chunked = size > 0;
                }
                let path = first.split(' ').nth(1).unwrap().to_owned();
                let sent = serde_json::from_slice::<Value>(&body).map(|v| v.to_string()).unwrap_or_default();
                log.lock().unwrap().push(format!("{path} {sent}"));
                let input = |node: &str, inputs: Value| json!({ node: { "input": { "required": inputs } } }).to_string().into_bytes();
                let answer = match path.split('?').next().unwrap() {
                    "/object_info/UNETLoader" => input("UNETLoader", json!({ "unet_name": unets })),
                    "/object_info/CLIPLoader" => input("CLIPLoader", json!({
                        "clip_name": [["qwen3vl_4b_int8.safetensors", "K\\qwen3vl_4b.safetensors"]], "type": [["flux3", "krea2"]]
                    })),
                    "/object_info/VAELoader" => input("VAELoader", json!({ "vae_name": [["qwen_image_vae.safetensors"]] })),
                    "/object_info/KSampler" => input("KSampler", json!({ "sampler_name": [["euler"]], "scheduler": [["simple"]] })),
                    "/object_info/LoraLoaderModelOnly" => input("LoraLoaderModelOnly", json!({ "lora_name": [[]] })),
                    "/prompt" => json!({ "prompt_id": "p1" }).to_string().into_bytes(),
                    "/history/p1" => json!({ "p1": { "outputs": { "9": { "images": [{ "filename": "a b.png", "subfolder": "", "type": "temp" }] } } } }).to_string().into_bytes(),
                    "/view" => imaging::thumbnail(&image::RgbImage::from_pixel(80, 60, image::Rgb([10, 90, 60])), 80),
                    _ => b"{}".to_vec(),
                };
                let head = format!("HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n", answer.len());
                stream.write_all(head.as_bytes()).unwrap();
                stream.write_all(&answer).unwrap();
            }
        });
        (url, asked)
    }

    #[test]
    fn a_cover_is_painted_and_nothing_stays_behind() {
        // The newer way to list choices.
        let (url, asked) = comfy(json!(["COMBO", { "options": ["other.safetensors", "K\\krea2_turbo.safetensors", "K\\krea2_turbo_int8.safetensors"] }]));
        let painting = Comfy::new(&url).paint("White camellias", 5).unwrap();
        assert!(painting.cover.starts_with(b"\xff\xd8") && painting.banner.starts_with(b"\xff\xd8"));
        let asked = asked.lock().unwrap();
        let count = |path: &str| asked.iter().filter(|a| a.starts_with(path)).count();
        assert_eq!((count("/prompt "), count("/history {\"delete\":[\"p1\"]}"), count("/free ")), (2, 2, 1));
        let prompt = asked.iter().find(|a| a.starts_with("/prompt ")).unwrap();
        // The small model, and the text encoder from its folder.
        for part in ["K\\\\krea2_turbo_int8.safetensors", "\"K\\\\qwen3vl_4b.safetensors\"", "White camellias", "PreviewImage"] {
            assert!(prompt.contains(part), "{part} in {prompt}");
        }
        assert!(asked.last().unwrap().starts_with("/free "), "the memory is freed at the end");
    }

    #[test]
    fn steps_fit_the_model() {
        let list = |names: &[&str]| names.iter().map(|n| n.to_string()).collect();
        let shelf = Shelf {
            unets: list(&["flux3_image_klein_int8.safetensors", "flux3_image_klein_sd_int8.safetensors", "krea2_turbo.safetensors"]),
            clips: list(&["qwen3vl_4b.safetensors"]),
            kinds: list(&["krea2", "flux3"]),
            vaes: list(&["flux2-vae.safetensors", "qwen_image_vae.safetensors"]),
            ..Shelf::default()
        };
        let found: Vec<_> = shelf.setups().into_iter().map(|s| (s.unet, s.steps)).collect();
        assert_eq!(found.iter().map(|f| f.1).collect::<Vec<_>>(), [8, 30, 8]);
        assert_eq!(shelf.best().unwrap().unet, "krea2_turbo.safetensors");
    }

    #[test]
    fn problems_are_told_apart() {
        let (url, _) = comfy(json!([["other.safetensors"]]));
        assert_eq!(Comfy::new(&url).paint("x", 1).err(), Some("comfy_models"));
        let closed = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        assert_eq!(Comfy::new(&format!("http://{closed}")).paint("x", 1).err(), Some("comfy"));
    }
}
