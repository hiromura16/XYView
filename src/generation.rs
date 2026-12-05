use crate::metadata::{Metadata, Tag};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::io::{self, BufReader, Read, Seek, SeekFrom, Write};
use std::path::Path;

const SIDECAR_LIMIT: u64 = 2 * 1024 * 1024;

pub fn read(path: &Path, xmp: bool, json: bool) -> io::Result<Metadata> {
    let embedded = crate::metadata::read(path, xmp);
    if !json {
        return embedded;
    }
    match embedded {
        Ok(mut metadata) => {
            add_sidecars(path, &mut metadata);
            Ok(metadata)
        }
        Err(error) => {
            let mut sidecar = Metadata {
                tags: Vec::new(),
                messages: Vec::new(),
            };
            add_sidecars(path, &mut sidecar);
            if sidecar.tags.is_empty() {
                Err(error)
            } else {
                Ok(sidecar)
            }
        }
    }
}

#[derive(Default)]
pub struct Details {
    pub settings: BTreeMap<String, Vec<String>>,
    pub prompts: Vec<String>,
    pub parameters: Option<String>,
    pub workflow: Option<Value>,
    pub api_prompt: Option<Value>,
}

impl Details {
    pub fn from_metadata(metadata: &Metadata) -> Self {
        let mut details = Self::default();
        for tag in &metadata.tags {
            match tag.name.to_ascii_lowercase().as_str() {
                "parameters" if details.parameters.is_none() => {
                    details.parameters = Some(tag.value.clone());
                    details.read_parameters(&tag.value);
                }
                "workflow" if details.workflow.is_none() => {
                    details.workflow = serde_json::from_str::<Value>(&tag.value)
                        .ok()
                        .filter(is_workflow);
                }
                "prompt" if details.api_prompt.is_none() => {
                    if let Some(api_prompt) = serde_json::from_str::<Value>(&tag.value)
                        .ok()
                        .filter(is_api_prompt)
                    {
                        details.read_nodes(&api_prompt);
                        details.api_prompt = Some(api_prompt);
                    } else if !tag.value.trim().is_empty() && !details.prompts.contains(&tag.value)
                    {
                        details.prompts.push(tag.value.clone());
                    }
                }
                _ => {}
            }
        }
        details
    }

    pub fn empty(&self) -> bool {
        self.settings.is_empty()
            && self.prompts.is_empty()
            && self.parameters.is_none()
            && self.workflow.is_none()
            && self.api_prompt.is_none()
    }

    fn add(&mut self, key: &str, value: &str) {
        let values = self.settings.entry(key.to_owned()).or_default();
        let value = value.trim();
        if !value.is_empty() && !values.iter().any(|item| item == value) {
            values.push(value.to_owned());
        }
    }

    fn read_parameters(&mut self, parameters: &str) {
        if let Some((prompt, tail)) = parameters.rsplit_once("\nSteps:") {
            if !prompt.trim().is_empty() {
                self.prompts.push(prompt.trim().to_owned());
            }
            let settings = format!("Steps:{tail}");
            for setting in settings.split(", ") {
                let Some((key, value)) = setting.split_once(':') else {
                    continue;
                };
                let name = match key.trim() {
                    "Steps" => "ステップ",
                    "Seed" => "シード",
                    "Model" => "モデル",
                    "Model hash" => "モデルのハッシュ",
                    "Sampler" => "サンプラー",
                    "CFG scale" => "CFG",
                    "Size" => "サイズ",
                    "Schedule type" => "スケジュール",
                    "Lora hashes" => "LoRAのハッシュ",
                    _ => continue,
                };
                self.add(name, value);
            }
        }
    }

    fn read_nodes(&mut self, prompt: &Value) {
        let Some(nodes) = prompt.as_object() else {
            return;
        };
        let mut ordered: Vec<_> = nodes.iter().collect();
        ordered.sort_by(|(first, _), (second, _)| {
            first
                .parse::<u64>()
                .unwrap_or(u64::MAX)
                .cmp(&second.parse::<u64>().unwrap_or(u64::MAX))
                .then_with(|| first.cmp(second))
        });
        for (_, node) in ordered {
            let Some(inputs) = node.get("inputs").and_then(Value::as_object) else {
                continue;
            };
            for (key, value) in inputs {
                if key == "text" {
                    if let Some(text) = value.as_str().filter(|text| !text.is_empty()) {
                        if !self.prompts.iter().any(|seen| seen == text) {
                            self.prompts.push(text.to_owned());
                        }
                    }
                    continue;
                }
                let name = match key.as_str() {
                    "seed" | "noise_seed" => "シード",
                    "steps" => "ステップ",
                    "ckpt_name" | "unet_name" => "モデル",
                    "lora_name" => "LoRA",
                    "strength_model" => "LoRA モデル強度",
                    "strength_clip" => "LoRA CLIP強度",
                    "cfg" | "guidance" => "CFG",
                    "sampler_name" => "サンプラー",
                    "scheduler" => "スケジュール",
                    "denoise" => "ノイズ除去強度",
                    _ => continue,
                };
                if let Some(value) = value.as_str() {
                    self.add(name, value);
                } else if value.is_number() {
                    self.add(name, &value.to_string());
                }
            }
        }
    }
}

fn is_workflow(value: &Value) -> bool {
    value.get("nodes").is_some_and(Value::is_array)
        && value
            .get("links")
            .is_some_and(|links| links.is_array() || links.is_object())
}

fn is_api_prompt(value: &Value) -> bool {
    value.as_object().is_some_and(|nodes| {
        !nodes.is_empty()
            && nodes
                .values()
                .all(|node| node.get("class_type").is_some_and(Value::is_string))
    })
}

pub fn add_sidecars(path: &Path, metadata: &mut Metadata) {
    let mut suffix = path.as_os_str().to_owned();
    suffix.push(".json");
    let paths = [
        suffix.into(),
        path.with_extension("workflow.json"),
        path.with_extension("prompt.json"),
        path.with_extension("json"),
    ];
    for path in paths {
        let Ok(file) = fs::File::open(&path) else {
            continue;
        };
        let mut contents = Vec::new();
        if file
            .take(SIDECAR_LIMIT + 1)
            .read_to_end(&mut contents)
            .is_err()
            || contents.len() as u64 > SIDECAR_LIMIT
        {
            continue;
        }
        let Ok(value) = serde_json::from_slice::<Value>(&contents) else {
            continue;
        };
        let source = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned());
        for (name, found) in [
            (
                "Workflow",
                value
                    .get("workflow")
                    .or_else(|| is_workflow(&value).then_some(&value)),
            ),
            (
                "Prompt",
                value
                    .get("prompt")
                    .or_else(|| is_api_prompt(&value).then_some(&value)),
            ),
            ("Parameters", value.get("parameters")),
        ] {
            if let Some(found) = found {
                metadata.tags.push(Tag {
                    key: format!("JSON:{name}"),
                    name: name.to_owned(),
                    family: "JSON".to_owned(),
                    value: found
                        .as_str()
                        .map_or_else(|| found.to_string(), str::to_owned),
                    source: source.clone(),
                });
            }
        }
    }
}

pub fn read_for_grouping(path: &Path, json: bool) -> Details {
    let mut metadata = Metadata {
        tags: Vec::new(),
        messages: Vec::new(),
    };
    if path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            extension.eq_ignore_ascii_case("png") || extension.eq_ignore_ascii_case("apng")
        })
    {
        let _ = png_text(path, &mut metadata.tags);
    }
    if json {
        add_sidecars(path, &mut metadata);
    }
    Details::from_metadata(&metadata)
}

fn png_text(path: &Path, tags: &mut Vec<Tag>) -> io::Result<()> {
    let input = fs::File::open(path)?;
    let length = input.metadata()?.len();
    let mut input = BufReader::new(input);
    let mut signature = [0; 8];
    input.read_exact(&mut signature)?;
    if &signature != b"\x89PNG\r\n\x1a\n" {
        return Ok(());
    }
    let mut budget = SIDECAR_LIMIT;
    while budget > 0 {
        let mut header = [0; 8];
        input.read_exact(&mut header)?;
        let size = u64::from(u32::from_be_bytes(header[..4].try_into().unwrap()));
        let kind = &header[4..];
        if kind == b"IEND" {
            return Ok(());
        }
        let start = input.stream_position()?;
        let Some(end) = start.checked_add(size + 4).filter(|&end| end <= length) else {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "PNGテキストが途中で終わっています",
            ));
        };
        if matches!(kind, b"tEXt" | b"iTXt" | b"comf") && size <= budget {
            let mut bytes = vec![0; size as usize];
            input.read_exact(&mut bytes)?;
            budget -= size;
            if let Some((name, value)) = read_text(kind, &bytes) {
                tags.push(Tag {
                    key: format!("PNG:{name}"),
                    name,
                    family: "PNG".to_owned(),
                    value,
                    source: None,
                });
            }
        }
        input.seek(SeekFrom::Start(end))?;
    }
    Ok(())
}

fn read_text(kind: &[u8], bytes: &[u8]) -> Option<(String, String)> {
    let separator = bytes.iter().position(|&byte| byte == 0)?;
    let name = std::str::from_utf8(&bytes[..separator]).ok()?;
    if !["prompt", "workflow", "parameters"]
        .iter()
        .any(|field| name.eq_ignore_ascii_case(field))
    {
        return None;
    }
    let mut content = &bytes[separator + 1..];
    if kind == b"iTXt" {
        if content.get(..2) != Some(&[0, 0]) {
            return None;
        }
        content = &content[2..];
        for _ in 0..2 {
            let part = content.iter().position(|&byte| byte == 0)?;
            content = &content[part + 1..];
        }
    }
    let value = match std::str::from_utf8(content) {
        Ok(value) => value.to_owned(),
        Err(_) if kind != b"iTXt" => content.iter().map(|&byte| char::from(byte)).collect(),
        Err(_) => return None,
    };
    Some((name.to_owned(), value))
}

pub fn save_json(path: &Path, data: &Value) -> io::Result<()> {
    if !path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("json"))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "保存先には .json を指定してください",
        ));
    }
    let folder = path
        .parent()
        .ok_or_else(|| io::Error::other("保存先が見つかりません"))?;
    let mut file = tempfile::NamedTempFile::new_in(folder)?;
    serde_json::to_writer_pretty(file.as_file_mut(), data)?;
    writeln!(file.as_file_mut())?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|error| error.error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_json_workflow_sampler_and_prompt_to_export() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("生成画像.png");
        let sidecar = temp.path().join("生成画像.png.json");
        let fixture = serde_json::json!({
            "workflow":{"nodes":[{"id":2}],"links":[]},
            "prompt":{"2":{"class_type":"KSampler","inputs":{"seed":18446744073709551615u64,"steps":20}},"3":{"class_type":"CLIPTextEncode","inputs":{"text":"冬の山"}}},
            "parameters":"雪の山\nSteps: 14, Seed: 12, Model: fixture"
        });
        fs::write(sidecar, fixture.to_string()).unwrap();
        let mut metadata = Metadata {
            tags: Vec::new(),
            messages: Vec::new(),
        };
        add_sidecars(&path, &mut metadata);
        let parsed = Details::from_metadata(&metadata);
        assert!(parsed.settings["シード"].contains(&u64::MAX.to_string()));
        assert!(parsed.settings["モデル"].contains(&"fixture".to_owned()));
        assert!(parsed.prompts.contains(&"冬の山".to_owned()));
        let export = temp.path().join("workflow.json");
        save_json(&export, &parsed.workflow.unwrap()).unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&fs::read(export).unwrap()).unwrap(),
            fixture["workflow"]
        );
    }
}
