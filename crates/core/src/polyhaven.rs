//! Poly Haven CC0 asset library client (HDRIs, PBR textures, and 3D glTF models).
//!
//! Uses Windows' built-in `curl.exe` (zero extra TLS/HTTP binary bloat) with local caching
//! under `%LOCALAPPDATA%\Rooter\cache\polyhaven`.

use crate::scene::{Material, Scene, unique};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

#[derive(Clone, Debug)]
pub struct AssetHit {
    pub id: String,
    pub name: String,
    pub categories: Vec<String>,
    pub tags: Vec<String>,
}

fn cache_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("Rooter").join("cache").join("polyhaven")
}

fn http_get_to_file(url: &str, dest: &Path) -> Result<(), String> {
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("can't create cache dir: {e}"))?;
    }
    let tmp = dest.with_extension("part");
    let out = Command::new("curl")
        .args([
            "-fsSL",
            "--connect-timeout",
            "12",
            "--max-time",
            "60",
            "-A",
            "Rooter3D/1.0",
            "-o",
        ])
        .arg(&tmp)
        .arg(url)
        .output()
        .map_err(|e| format!("can't run curl to reach Poly Haven: {e}"))?;
    if !out.status.success() {
        let _ = std::fs::remove_file(&tmp);
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(format!("download failed for {url}: {}", err.trim()));
    }
    std::fs::rename(&tmp, dest).map_err(|e| format!("can't finalize cached file: {e}"))?;
    Ok(())
}

fn http_get_json(url: &str, cache_name: &str, max_age_secs: u64) -> Result<Value, String> {
    let path = cache_dir().join(cache_name);
    let fresh = std::fs::metadata(&path)
        .and_then(|m| m.modified())
        .and_then(|t| t.elapsed().map_err(std::io::Error::other))
        .is_ok_and(|age| age.as_secs() < max_age_secs);
    if !fresh {
        http_get_to_file(url, &path)?;
    }
    let bytes = std::fs::read(&path).map_err(|e| format!("can't read cached json: {e}"))?;
    serde_json::from_slice(&bytes).map_err(|e| format!("bad JSON from Poly Haven: {e}"))
}

/// Searches Poly Haven CC0 catalog (`kind`: `"hdris"`, `"textures"`, or `"models"`).
pub fn search(kind: &str, query: &str, limit: usize) -> Result<Vec<AssetHit>, String> {
    let api_t = match kind.to_lowercase().as_str() {
        "hdri" | "hdris" => "hdris",
        "texture" | "textures" | "material" | "materials" => "textures",
        "model" | "models" => "models",
        other => return Err(format!("unknown asset kind \"{other}\"; use hdris, textures, or models")),
    };
    let json = http_get_json(
        &format!("https://api.polyhaven.com/assets?t={api_t}"),
        &format!("catalog_{api_t}.json"),
        86_400,
    )?;
    let obj = json.as_object().ok_or("unexpected Poly Haven catalog format")?;
    let terms: Vec<String> = query
        .split_whitespace()
        .map(|s| s.to_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    let mut hits: Vec<(i32, AssetHit)> = Vec::new();
    for (id, info) in obj {
        let name = info.get("name").and_then(Value::as_str).unwrap_or(id).to_owned();
        let categories: Vec<String> = info
            .get("categories")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).map(str::to_owned).collect())
            .unwrap_or_default();
        let tags: Vec<String> = info
            .get("tags")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).map(str::to_owned).collect())
            .unwrap_or_default();
        let hay = format!(
            "{} {} {} {}",
            id.to_lowercase(),
            name.to_lowercase(),
            categories.join(" ").to_lowercase(),
            tags.join(" ").to_lowercase()
        );
        if terms.iter().all(|t| hay.contains(t.as_str())) {
            let mut score = info.get("download_count").and_then(Value::as_i64).unwrap_or(0).min(1_000_000) as i32;
            if !terms.is_empty() && terms.iter().all(|t| id.to_lowercase().contains(t.as_str())) {
                score += 500_000;
            }
            hits.push((score, AssetHit { id: id.clone(), name, categories, tags }));
        }
    }
    hits.sort_by(|a, b| b.0.cmp(&a.0));
    Ok(hits.into_iter().take(limit.clamp(1, 50)).map(|(_, h)| h).collect())
}

fn fetch_files_manifest(id: &str) -> Result<Value, String> {
    let safe = id.trim();
    if safe.is_empty() || !safe.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
        return Err(format!("invalid Poly Haven asset id \"{id}\""));
    }
    http_get_json(&format!("https://api.polyhaven.com/files/{safe}"), &format!("files_{safe}.json"), 86_400)
}

fn download_cached(url: &str, rel_path: &Path) -> Result<PathBuf, String> {
    let dest = cache_dir().join(rel_path);
    if !dest.exists() {
        http_get_to_file(url, &dest)?;
    }
    Ok(dest)
}

/// Downloads a Poly Haven `.hdr` HDRI and applies it directly to `scene.hdri` & `scene.world`.
pub fn apply_hdri(
    scene: &mut Scene,
    id: &str,
    resolution: &str,
    rotation: Option<f32>,
    strength: Option<f32>,
    show_background: Option<bool>,
) -> Result<String, String> {
    let manifest = fetch_files_manifest(id)?;
    let res = if resolution.is_empty() { "1k" } else { resolution };
    let url = manifest
        .pointer(&format!("/hdri/{res}/hdr/url"))
        .or_else(|| manifest.pointer("/hdri/1k/hdr/url"))
        .or_else(|| manifest.pointer("/hdri/2k/hdr/url"))
        .and_then(Value::as_str)
        .ok_or_else(|| format!("Poly Haven asset \"{id}\" has no .hdr file at \"{res}\""))?;
    let local = download_cached(url, &PathBuf::from("hdris").join(format!("{id}_{res}.hdr")))?;
    let data = crate::texture::load_hdri(&local, Some(id))?;
    let (w, h) = (data.width, data.height);
    scene.world.hdri = Some(data.name.clone());
    scene.hdri = Some(Arc::new(data));
    if let Some(r) = rotation {
        scene.world.rotation = r;
    }
    if let Some(s) = strength {
        scene.world.light = s.clamp(0.0, 100.0);
    }
    if let Some(show) = show_background {
        scene.world.show_hdri = show;
    }
    Ok(format!("loaded Poly Haven HDRI \"{id}\" ({res}, {w}x{h})"))
}

/// Downloads a Poly Haven PBR material (Diffuse, Normal GL, Roughness, AO, Metallic) and creates/updates a material.
pub fn apply_texture(
    scene: &mut Scene,
    id: &str,
    resolution: &str,
    material_name: Option<&str>,
    uv_scale: Option<[f32; 2]>,
) -> Result<String, String> {
    let manifest = fetch_files_manifest(id)?;
    let res = if resolution.is_empty() { "1k" } else { resolution };

    let pick_url = |channel: &str| -> Option<(&str, &str)> {
        for fmt in ["jpg", "png"] {
            if let Some(u) = manifest.pointer(&format!("/{channel}/{res}/{fmt}/url")).and_then(Value::as_str) {
                return Some((u, fmt));
            }
            if let Some(u) = manifest.pointer(&format!("/{channel}/1k/{fmt}/url")).and_then(Value::as_str) {
                return Some((u, fmt));
            }
        }
        None
    };

    let mut load_channel = |channels: &[&str], tag: &str, srgb: bool| -> Result<Option<String>, String> {
        for &ch in channels {
            if let Some((url, ext)) = pick_url(ch) {
                let rel = PathBuf::from("textures").join(id).join(format!("{id}_{res}_{tag}.{ext}"));
                let path = download_cached(url, &rel)?;
                let img = crate::texture::load_image(&path, Some(&format!("{id}_{tag}")), srgb)?;
                return Ok(Some(scene.put_image(img)));
            }
        }
        Ok(None)
    };

    let color_map = load_channel(&["Diffuse", "diff", "albedo"], "albedo", true)?;
    let normal_map = load_channel(&["nor_gl", "Normal"], "normal", false)?;
    let roughness_map = load_channel(&["Rough", "rough"], "rough", false)?;
    let ao_map = load_channel(&["AO", "ao"], "ao", false)?;
    let metallic_map = load_channel(&["Metal", "metal"], "metal", false)?;

    if color_map.is_none() && normal_map.is_none() && roughness_map.is_none() {
        return Err(format!("Poly Haven asset \"{id}\" has no recognizable PBR texture channels at \"{res}\""));
    }

    let mat_name = material_name
        .map(str::to_owned)
        .unwrap_or_else(|| unique(id, |n| scene.material(n).is_some()));
    if scene.material(&mat_name).is_none() {
        scene.materials.push(Material { name: mat_name.clone(), ..Default::default() });
    }
    let m = scene.materials.iter_mut().find(|m| m.name == mat_name).ok_or("gone")?;
    m.color = [1.0; 3];
    m.color_map = color_map;
    m.normal_map = normal_map;
    m.normal_strength = 1.0;
    m.roughness_map = roughness_map;
    m.roughness = 1.0;
    m.ao_map = ao_map;
    if metallic_map.is_some() {
        m.metallic_map = metallic_map;
        m.metallic = 1.0;
    }
    if let Some(s) = uv_scale {
        m.uv_scale = s;
    }
    Ok(format!("created Poly Haven PBR material \"{mat_name}\" from \"{id}\" ({res})"))
}

/// Downloads a Poly Haven 3D glTF model (with its `.bin` and PBR textures) and imports it into the scene!
pub fn import_model(scene: &mut Scene, id: &str, resolution: &str) -> Result<String, String> {
    let manifest = fetch_files_manifest(id)?;
    let res = if resolution.is_empty() { "1k" } else { resolution };
    let entry = manifest
        .pointer(&format!("/gltf/{res}/gltf"))
        .or_else(|| manifest.pointer("/gltf/1k/gltf"))
        .or_else(|| manifest.pointer("/gltf/2k/gltf"))
        .ok_or_else(|| format!("Poly Haven model \"{id}\" has no glTF at \"{res}\""))?;
    let main_url = entry.get("url").and_then(Value::as_str).ok_or("missing glTF url")?;
    let model_dir = PathBuf::from("models").join(format!("{id}_{res}"));
    let main_file = download_cached(main_url, &model_dir.join(format!("{id}.gltf")))?;

    // Download every companion include (.bin + PBR textures) alongside the .gltf!
    if let Some(includes) = entry.get("include").and_then(Value::as_object) {
        for (rel_str, info) in includes {
            if let Some(inc_url) = info.get("url").and_then(Value::as_str) {
                if !rel_str.contains("..") && !rel_str.starts_with(['/', '\\']) {
                    let _ = download_cached(inc_url, &model_dir.join(rel_str));
                }
            }
        }
    }
    crate::io::import(scene, &main_file)
}
