//! 内联大图自动压缩（移植自 XingchiCompactor / image-guard.mjs）。
//!
//! 星驰等第三方上游对请求体里的内联 base64 图片有 ~1 MB 上限。这里扫描
//! `input` / `messages` 里的 `input_image`、`image_url`、`image` 节点，
//! 超过 `DEFAULT_IMAGE_LIMIT`（950 KB，严格低于 1,048,576 bytes）的图片用
//! macOS 自带 `/usr/bin/sips` 阶梯压缩成 JPEG，结果按 SHA-256 缓存在内存里。

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use base64::Engine as _;
use serde_json::Value;
use sha2::{Digest, Sha256};

pub const DEFAULT_IMAGE_LIMIT: usize = 950 * 1024;
const MAX_INPUT_BYTES: usize = 32 * 1024 * 1024;
const MAX_CACHE_ITEMS: usize = 64;
const SIPS_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Clone, Debug)]
struct CachedImage {
    mime: &'static str,
    base64: String,
    before_bytes: usize,
    after_bytes: usize,
}

static IMAGE_CACHE: LazyLock<Mutex<VecDeque<(String, CachedImage)>>> =
    LazyLock::new(|| Mutex::new(VecDeque::new()));

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn cache_get(key: &str) -> Option<CachedImage> {
    let mut cache = IMAGE_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    let pos = cache.iter().position(|(k, _)| k == key)?;
    let entry = cache.remove(pos).expect("position just found");
    let value = entry.1.clone();
    cache.push_back(entry); // LRU：取用后移到队尾
    Some(value)
}

fn cache_put(key: String, value: CachedImage) {
    let mut cache = IMAGE_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(pos) = cache.iter().position(|(k, _)| *k == key) {
        cache.remove(pos);
    }
    cache.push_back((key, value));
    while cache.len() > MAX_CACHE_ITEMS {
        cache.pop_front();
    }
}

#[derive(Clone, Debug, Default)]
pub struct ImageGuardStats {
    pub compressed: usize,
    pub saved_bytes: usize,
}

/// 将超出 `limit_bytes` 的图片字节流压缩至 `limit_bytes` 以内。
/// 返回 `None` 表示不用动（本来就不超限 / 太大 / 压不下来）。
pub async fn compress_image_base64(base64_data: &str, limit_bytes: usize) -> Option<CachedImage> {
    if base64_data.is_empty() {
        return None;
    }
    let clean: String = base64_data
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    let raw = base64::engine::general_purpose::STANDARD
        .decode(clean.as_bytes())
        .ok()?;
    let before_bytes = raw.len();
    if before_bytes <= limit_bytes || before_bytes > MAX_INPUT_BYTES {
        return None;
    }

    let hash = format!("{:x}", Sha256::digest(&raw));
    let cache_key = format!("{hash}:{limit_bytes}");
    if let Some(hit) = cache_get(&cache_key) {
        return Some(hit);
    }

    let tmp_dir = std::env::temp_dir().join(format!(
        "xc-imgguard-{}-{}",
        std::process::id(),
        TMP_COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&tmp_dir).ok()?;
    let in_file = tmp_dir.join("input.img");
    let out_file = tmp_dir.join("output.jpg");

    let result = compress_via_sips(
        &raw, &in_file, &out_file, limit_bytes, before_bytes, &cache_key,
    )
    .await;
    let _ = std::fs::remove_dir_all(&tmp_dir);
    result
}

#[allow(clippy::too_many_arguments)]
async fn compress_via_sips(
    raw: &[u8],
    in_file: &std::path::Path,
    out_file: &std::path::Path,
    limit_bytes: usize,
    before_bytes: usize,
    cache_key: &str,
) -> Option<CachedImage> {
    if std::fs::write(in_file, raw).is_err() {
        return None;
    }

    // 阶梯压缩策略：优先保持清晰度（先降 JPEG 质量，必要时再渐进缩小长边）
    let steps: [(Option<u32>, u32); 7] = [
        (None, 82),
        (None, 68),
        (Some(2048), 75),
        (Some(1600), 72),
        (Some(1400), 62),
        (Some(1200), 55),
        (Some(960), 50),
    ];

    let mut best: Option<Vec<u8>> = None;
    for (max_dim, quality) in steps {
        let mut cmd = tokio::process::Command::new("/usr/bin/sips");
        cmd.arg("-s")
            .arg("format")
            .arg("jpeg")
            .arg("-s")
            .arg("formatOptions")
            .arg(quality.to_string());
        if let Some(max_dim) = max_dim {
            cmd.arg("-Z").arg(max_dim.to_string());
        }
        cmd.arg(in_file).arg("--out").arg(out_file);
        cmd.stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());

        let ran = matches!(
            tokio::time::timeout(SIPS_TIMEOUT, cmd.status()).await,
            Ok(Ok(status)) if status.success()
        );
        if !ran {
            continue;
        }
        let Ok(buf) = std::fs::read(out_file) else {
            continue;
        };
        if best.as_ref().is_none_or(|b| buf.len() < b.len()) {
            best = Some(buf.clone());
        }
        if buf.len() <= limit_bytes {
            let res = CachedImage {
                mime: "image/jpeg",
                base64: base64::engine::general_purpose::STANDARD.encode(&buf),
                before_bytes,
                after_bytes: buf.len(),
            };
            cache_put(cache_key.to_string(), res.clone());
            return Some(res);
        }
    }

    if let Some(best_buf) = best {
        if best_buf.len() < before_bytes {
            return Some(CachedImage {
                mime: "image/jpeg",
                base64: base64::engine::general_purpose::STANDARD.encode(&best_buf),
                before_bytes,
                after_bytes: best_buf.len(),
            });
        }
    }
    None
}

async fn process_data_url(url: &str, limit_bytes: usize, stats: &mut ImageGuardStats) -> String {
    if !url.starts_with("data:image/") {
        return url.to_string();
    }
    let Some(comma) = url.find(',') else {
        return url.to_string();
    };
    let header = &url[..comma];
    if !header.ends_with(";base64") {
        return url.to_string();
    }
    let b64 = &url[comma + 1..];
    match compress_image_base64(b64, limit_bytes).await {
        Some(res) => {
            stats.compressed += 1;
            stats.saved_bytes += res.before_bytes.saturating_sub(res.after_bytes);
            format!("data:{};base64,{}", res.mime, res.base64)
        }
        None => url.to_string(),
    }
}

async fn visit_node(node: &mut Value, limit_bytes: usize, stats: &mut ImageGuardStats) {
    match node {
        Value::Array(items) => {
            for item in items {
                Box::pin(visit_node(item, limit_bytes, stats)).await;
            }
        }
        Value::Object(_) => {
            let kind = node
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            if kind == "input_image" || kind == "image_url" || kind == "image" {
                if let Some(Value::String(url)) = node.get("image_url") {
                    let next = process_data_url(url, limit_bytes, stats).await;
                    node["image_url"] = Value::String(next);
                } else if let Some(url) = node
                    .get("image_url")
                    .and_then(Value::as_object)
                    .and_then(|o| o.get("url"))
                    .and_then(Value::as_str)
                    .map(str::to_string)
                {
                    let next = process_data_url(&url, limit_bytes, stats).await;
                    node["image_url"]["url"] = Value::String(next);
                }

                let source_is_base64 = node
                    .get("source")
                    .and_then(Value::as_object)
                    .is_some_and(|s| {
                        s.get("type").and_then(Value::as_str) == Some("base64")
                            && s.get("data").and_then(Value::as_str).is_some()
                    });
                if source_is_base64 {
                    let data = node["source"]["data"].as_str().unwrap_or("").to_string();
                    if let Some(res) = compress_image_base64(&data, limit_bytes).await {
                        node["source"]["data"] = Value::String(res.base64.clone());
                        node["source"]["media_type"] = Value::String(res.mime.to_string());
                        stats.compressed += 1;
                        stats.saved_bytes += res.before_bytes.saturating_sub(res.after_bytes);
                    }
                }
                return;
            }

            for key in ["content", "output"] {
                if let Some(child) = node.as_object_mut().and_then(|o| o.get_mut(key)) {
                    if child.is_array() {
                        Box::pin(visit_node(child, limit_bytes, stats)).await;
                    }
                }
            }
        }
        _ => {}
    }
}

/// 扫描请求体 `input` / `messages` 中的内联图片并按需压缩（原地修改）。
pub async fn protect_images(body: &mut Value, limit_bytes: usize) -> ImageGuardStats {
    let mut stats = ImageGuardStats::default();
    let Some(obj) = body.as_object_mut() else {
        return stats;
    };
    for key in ["input", "messages"] {
        if let Some(child) = obj.get_mut(key) {
            if child.is_array() {
                Box::pin(visit_node(child, limit_bytes, &mut stats)).await;
            }
        }
    }
    stats
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn small_image_is_left_untouched() {
        // 1x1 透明 PNG，远小于 950 KB，应直接返回 None，不调用 sips
        let tiny = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
        assert!(compress_image_base64(tiny, DEFAULT_IMAGE_LIMIT).await.is_none());
    }

    #[tokio::test]
    async fn invalid_base64_is_ignored() {
        assert!(compress_image_base64("!!!not-base64!!!", DEFAULT_IMAGE_LIMIT).await.is_none());
    }

    #[tokio::test]
    async fn protect_images_walks_nested_nodes() {
        let mut body = serde_json::json!({
            "input": [
                {"type": "message", "role": "user", "content": [
                    {"type": "input_image", "image_url": "data:image/png;base64,AAAA"}
                ]}
            ]
        });
        let stats = protect_images(&mut body, DEFAULT_IMAGE_LIMIT).await;
        assert_eq!(stats.compressed, 0);
        assert_eq!(
            body["input"][0]["content"][0]["image_url"],
            "data:image/png;base64,AAAA"
        );
    }
}
