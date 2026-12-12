//! Asset status and meter-friendly downloads for tokenizers and weights.

use crate::model_tokenizers::ASSETS;
use crate::settings::ResolvedPaths;
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use tokio::io::AsyncWriteExt;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TokenizerAssetStatus {
    pub name: String,
    pub family: String,
    pub filename: String,
    pub path: PathBuf,
    pub present: bool,
    pub size_bytes: u64,
    pub url: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WeightsStatus {
    pub backend: String,
    pub model_id: String,
    pub dir: PathBuf,
    pub present: bool,
    pub size_bytes: u64,
    pub files: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CacheDirStatus {
    pub path: PathBuf,
    pub size_bytes: u64,
    pub file_count: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AssetsStatus {
    pub tokenizers: Vec<TokenizerAssetStatus>,
    pub weights: WeightsStatus,
    pub cache_dirs: ResolvedPaths,
    pub db: CacheDirStatus,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssetProgressPhase {
    Started,
    Downloading,
    Verifying,
    Finished,
    Failed,
    Skipped,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AssetProgress {
    pub asset: String,
    pub phase: AssetProgressPhase,
    pub bytes_downloaded: u64,
    pub bytes_total: Option<u64>,
    pub percent: Option<f32>,
    pub message: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct DownloadAssetsRequest {
    /// Tokenizer names/families/aliases; `None` means all registered assets.
    pub tokenizers: Option<Vec<String>>,
    pub weights: bool,
}

pub fn status(resolved: &ResolvedPaths, model_id: &str) -> AssetsStatus {
    let tokenizers = ASSETS
        .iter()
        .map(|asset| {
            let path = resolved.tokenizers_dir.join(asset.filename);
            let size_bytes = std::fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0);
            TokenizerAssetStatus {
                name: asset.name.to_string(),
                family: asset.family.to_string(),
                filename: asset.filename.to_string(),
                present: path.exists(),
                path,
                size_bytes,
                url: asset.url.to_string(),
            }
        })
        .collect();
    let weights = weights_status(&resolved.weights_dir, model_id);
    let db = cache_dir_status(&resolved.data_dir);
    AssetsStatus {
        tokenizers,
        weights,
        cache_dirs: resolved.clone(),
        db,
    }
}

pub fn weights_status(dir: &Path, model_id: &str) -> WeightsStatus {
    // fastembed lowercases the model id in the HF cache directory, so fall back
    // to a case-insensitive search for the intfloat model snapshot.
    let mut model_dir = dir.join(format!("models--intfloat--{model_id}"));
    if !model_dir.exists() {
        if let Ok(entries) = std::fs::read_dir(dir) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_lowercase();
                if name.starts_with("models--intfloat--") && name.contains("multilingual") {
                    model_dir = entry.path();
                    break;
                }
            }
        }
    }
    let present = model_dir.exists();
    let (size_bytes, _) = if present {
        dir_stats(&model_dir)
    } else {
        (0, 0)
    };
    let mut files = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&model_dir) {
        for entry in entries.flatten() {
            if let Some(name) = entry.file_name().to_str() {
                files.push(name.to_string());
            }
        }
    }
    files.sort();
    WeightsStatus {
        backend: "fastembed".to_string(),
        model_id: model_id.to_string(),
        dir: model_dir,
        present,
        size_bytes,
        files,
    }
}

pub fn cache_dir_status(path: &Path) -> CacheDirStatus {
    let (size_bytes, file_count) = dir_stats(path);
    CacheDirStatus {
        path: path.to_path_buf(),
        size_bytes,
        file_count,
    }
}

fn dir_stats(path: &Path) -> (u64, usize) {
    let mut bytes = 0u64;
    let mut files = 0usize;
    if let Ok(entries) = std::fs::read_dir(path) {
        for entry in entries.flatten() {
            let meta = match entry.metadata() {
                Ok(meta) => meta,
                Err(_) => continue,
            };
            if meta.is_dir() {
                let (child_bytes, child_files) = dir_stats(&entry.path());
                bytes += child_bytes;
                files += child_files;
            } else {
                bytes += meta.len();
                files += 1;
            }
        }
    }
    (bytes, files)
}

/// Downloads tokenizers to `.part` files, validates the JSON, then renames into
/// place. Existing files are never re-fetched.
pub async fn download_tokenizers(
    dir: &Path,
    only: Option<&[String]>,
    progress: &(dyn Fn(AssetProgress) + Send + Sync),
) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    let client = reqwest::Client::builder()
        .user_agent(concat!("rustybot/", env!("CARGO_PKG_VERSION")))
        .build()
        .context("build asset client")?;

    for asset in ASSETS {
        if let Some(only) = only {
            let selected = only.iter().any(|want| {
                asset.name.eq_ignore_ascii_case(want)
                    || asset.family.eq_ignore_ascii_case(want)
                    || asset
                        .aliases
                        .iter()
                        .any(|alias| alias.eq_ignore_ascii_case(want))
            });
            if !selected {
                continue;
            }
        }
        let path = dir.join(asset.filename);
        if path.exists() {
            progress(AssetProgress {
                asset: asset.name.to_string(),
                phase: AssetProgressPhase::Skipped,
                bytes_downloaded: std::fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0),
                bytes_total: None,
                percent: Some(100.0),
                message: Some("already present".to_string()),
            });
            continue;
        }

        progress(AssetProgress {
            asset: asset.name.to_string(),
            phase: AssetProgressPhase::Started,
            bytes_downloaded: 0,
            bytes_total: None,
            percent: None,
            message: None,
        });
        let response = client
            .get(asset.url)
            .send()
            .await
            .with_context(|| format!("GET {}", asset.url))?;
        if !response.status().is_success() {
            bail!("{} returned HTTP {}", asset.url, response.status());
        }
        let total = response.content_length();
        let part = dir.join(format!("{}.part", asset.filename));
        let mut file = tokio::fs::File::create(&part)
            .await
            .with_context(|| format!("create {}", part.display()))?;
        let mut downloaded = 0u64;
        let mut last_report = 0u64;
        let mut response = response;
        while let Some(chunk) = response
            .chunk()
            .await
            .with_context(|| format!("read {}", asset.url))?
        {
            file.write_all(&chunk).await?;
            downloaded += chunk.len() as u64;
            if downloaded - last_report >= 256 * 1024 || total == Some(downloaded) {
                last_report = downloaded;
                progress(AssetProgress {
                    asset: asset.name.to_string(),
                    phase: AssetProgressPhase::Downloading,
                    bytes_downloaded: downloaded,
                    bytes_total: total,
                    percent: total.map(|total| downloaded as f32 / total as f32 * 100.0),
                    message: None,
                });
            }
        }
        file.flush().await?;
        drop(file);

        progress(AssetProgress {
            asset: asset.name.to_string(),
            phase: AssetProgressPhase::Verifying,
            bytes_downloaded: downloaded,
            bytes_total: total,
            percent: Some(100.0),
            message: None,
        });
        let bytes = std::fs::read(&part)?;
        if let Err(error) = serde_json::from_slice::<serde_json::Value>(&bytes) {
            let _ = std::fs::remove_file(&part);
            progress(AssetProgress {
                asset: asset.name.to_string(),
                phase: AssetProgressPhase::Failed,
                bytes_downloaded: downloaded,
                bytes_total: total,
                percent: None,
                message: Some(format!("invalid JSON: {error}")),
            });
            bail!("{} is not valid JSON", asset.url);
        }
        std::fs::rename(&part, &path)?;
        progress(AssetProgress {
            asset: asset.name.to_string(),
            phase: AssetProgressPhase::Finished,
            bytes_downloaded: downloaded,
            bytes_total: total,
            percent: Some(100.0),
            message: None,
        });
    }
    Ok(())
}
