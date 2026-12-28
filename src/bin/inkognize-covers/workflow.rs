//! The user's own ComfyUI workflows, saved there with "Export (API)".

use serde::Serialize;
use serde_json::{Map, Value};

const WORDS: &str = "%prompt%";

/// What of a workflow can be filled in.
#[derive(Debug, PartialEq, Serialize)]
pub struct Found {
    size: bool,
    seed: bool,
}

/// Put the description, the size and the seed where they belong.
pub fn fill(workflow: &Value, text: &str, [w, h]: [u32; 2], seed: u32) -> Result<(Value, Found), &'static str> {
    let mut nodes = workflow.clone();
    let all = nodes.as_object_mut().ok_or("workflow_format")?;
    if all.is_empty() || !all.values().all(|n| n["class_type"].is_string() && n["inputs"].is_object()) {
        return Err("workflow_format");
    }
    let marked = all.values().any(|n| inputs(n).any(|(_, v)| v.as_str().is_some_and(|s| s.contains(WORDS))));
    let place = if marked { None } else { Some(text_node(all).ok_or("workflow_text")?) };
    let mut found = Found { size: false, seed: false };
    for (id, node) in all.iter_mut() {
        let Some(inputs) = node["inputs"].as_object_mut() else { continue };
        if place.as_ref().is_some_and(|(at, _)| at == id) {
            inputs.insert(place.as_ref().unwrap().1.clone(), text.into());
        }
        let is_number = |inputs: &Map<String, Value>, key: &str| inputs.get(key).is_some_and(Value::is_number);
        // Only where a picture begins, not where one is scaled.
        if is_number(inputs, "width") && is_number(inputs, "height") && inputs.contains_key("batch_size") {
            inputs.insert("width".into(), w.into());
            inputs.insert("height".into(), h.into());
            found.size = true;
        }
        for key in ["seed", "noise_seed"] {
            if is_number(inputs, key) {
                inputs.insert(key.into(), seed.into());
                found.seed = true;
            }
        }
        for value in inputs.values_mut() {
            let Some(old) = value.as_str() else { continue };
            for (mark, number) in [("%width%", w), ("%height%", h), ("%seed%", seed)] {
                if old == mark {
                    found.size |= mark != "%seed%";
                    found.seed |= mark == "%seed%";
                    *value = number.into();
                    break;
                }
            }
            if let Some(old) = value.as_str().filter(|s| s.contains(WORDS)) {
                *value = old.replace(WORDS, text).into();
            }
        }
    }
    Ok((nodes, found))
}

fn inputs(node: &Value) -> impl Iterator<Item = (&String, &Value)> {
    node["inputs"].as_object().into_iter().flatten()
}

/// The text box that leads to what a sampler should paint.
fn text_node(all: &Map<String, Value>) -> Option<(String, String)> {
    // `conditioning` and `guider` lead there in workflows with a separate guider.
    const WAYS: [&str; 4] = ["positive", "guider", "conditioning", "cond"];
    const BOXES: [&str; 4] = ["text", "prompt", "value", "string"];
    let link = |v: &Value| v.as_array().and_then(|l| l.first()?.as_str().map(String::from));
    let mut next: Vec<String> = all.values().flat_map(|n| WAYS[..2].iter().filter_map(|way| link(&n["inputs"][*way]))).collect();
    let mut seen = Vec::new();
    while !next.is_empty() {
        let id = next.remove(0);
        if seen.contains(&id) {
            continue;
        }
        let node = all.get(&id)?;
        if let Some(key) = BOXES.iter().find(|key| node["inputs"][**key].is_string()) {
            return Some((id, (*key).into()));
        }
        next.extend(WAYS.iter().chain(&BOXES).filter_map(|key| link(&node["inputs"][*key])));
        seen.push(id);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn simple() -> Value {
        json!({
            "3": { "class_type": "KSampler", "inputs": { "seed": 1, "positive": ["20", 0], "negative": ["7", 0], "latent_image": ["5", 0] } },
            "5": { "class_type": "EmptyLatentImage", "inputs": { "width": 512, "height": 512, "batch_size": 1 } },
            "6": { "class_type": "CLIPTextEncode", "inputs": { "text": "old words", "clip": ["4", 1] } },
            "7": { "class_type": "CLIPTextEncode", "inputs": { "text": "ugly", "clip": ["4", 1] } },
            "8": { "class_type": "ImageScale", "inputs": { "width": 99, "height": 99 } },
            "20": { "class_type": "FluxGuidance", "inputs": { "guidance": 3.5, "conditioning": ["6", 0] } }
        })
    }

    #[test]
    fn the_right_boxes_are_filled() {
        let (filled, found) = fill(&simple(), "Koi", [832, 1312], 7).unwrap();
        assert_eq!(found, Found { size: true, seed: true });
        assert_eq!(filled["6"]["inputs"]["text"], "Koi");
        assert_eq!(filled["7"]["inputs"]["text"], "ugly");
        assert_eq!(filled["3"]["inputs"]["seed"], 7);
        assert_eq!((&filled["5"]["inputs"]["height"], &filled["8"]["inputs"]["height"]), (&json!(1312), &json!(99)));
    }

    #[test]
    fn marks_come_before_guesses() {
        let mut own = simple();
        own["7"]["inputs"]["text"] = "blurry, %prompt%".into();
        own["8"]["inputs"]["width"] = "%width%".into();
        let (filled, _) = fill(&own, "Koi", [832, 1312], 7).unwrap();
        assert_eq!(filled["6"]["inputs"]["text"], "old words");
        assert_eq!(filled["7"]["inputs"]["text"], "blurry, Koi");
        assert_eq!(filled["8"]["inputs"]["width"], 832);
    }

    #[test]
    fn other_files_are_refused() {
        // What ComfyUI saves without "API".
        assert_eq!(fill(&json!({ "nodes": [], "links": [] }), "", [1, 1], 1).unwrap_err(), "workflow_format");
        assert_eq!(fill(&json!({ "1": { "class_type": "LoadImage", "inputs": {} } }), "", [1, 1], 1).unwrap_err(), "workflow_text");
    }
}
