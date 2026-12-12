use anyhow::{Context, Result};

/// Local embedding backend. Vectors are L2-normalized before storage.
pub trait Embedder: Send + Sync {
    fn dim(&self) -> usize;
    fn model_id(&self) -> &str;
    /// Embeds passages/documents; applies the model's passage prefix if any.
    fn embed_documents(&self, texts: &[String]) -> Result<Vec<Vec<f32>>>;
    /// Embeds a query; applies the model's query prefix if any.
    fn embed_query(&self, text: &str) -> Result<Vec<f32>> {
        let mut out = self.embed_documents(&[text.to_string()])?;
        out.pop().context("embedder returned no vector for query")
    }
}

pub fn normalize(v: &mut [f32]) {
    let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if norm > 1e-12 {
        for x in v.iter_mut() {
            *x /= norm;
        }
    }
}

pub fn normalized(mut v: Vec<f32>) -> Vec<f32> {
    normalize(&mut v);
    v
}

#[cfg(feature = "fastembed")]
pub fn build_fast_embedder() -> anyhow::Result<std::sync::Arc<dyn Embedder>> {
    Ok(std::sync::Arc::new(
        fast::FastEmbedder::multilingual_small()?
    ))
}

#[cfg(not(feature = "fastembed"))]
pub fn build_fast_embedder() -> anyhow::Result<std::sync::Arc<dyn Embedder>> {
    anyhow::bail!("rebuild with --features fastembed to use the local ONNX embedder")
}

pub fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

/// Deterministic hashed bag-of-words embedder. No network; good for wiring tests.
pub struct HashEmbedder {
    dim: usize,
    model_id: String,
}

impl HashEmbedder {
    pub fn new(dim: usize) -> Self {
        Self {
            dim,
            model_id: format!("hash-{dim}"),
        }
    }
}

impl Default for HashEmbedder {
    fn default() -> Self {
        Self::new(384)
    }
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

impl Embedder for HashEmbedder {
    fn dim(&self) -> usize {
        self.dim
    }
    fn model_id(&self) -> &str {
        &self.model_id
    }
    fn embed_documents(&self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        let mut out = Vec::with_capacity(texts.len());
        for text in texts {
            let mut v = vec![0f32; self.dim];
            for word in text.split(|c: char| !c.is_alphanumeric()) {
                if word.is_empty() {
                    continue;
                }
                let lower = word.to_ascii_lowercase();
                let h = fnv1a64(lower.as_bytes());
                let idx = (h as usize) % self.dim;
                let sign = if (h >> 63) & 1 == 0 { 1.0 } else { -1.0 };
                v[idx] += sign;
            }
            normalize(&mut v);
            out.push(v);
        }
        Ok(out)
    }
}

#[cfg(feature = "fastembed")]
pub mod fast {
    use super::{Embedder, normalize};
    use anyhow::{Context, Result, anyhow};
    use std::sync::Mutex;

    pub struct FastEmbedder {
        // fastembed's `embed` takes `&mut self`; the trait is `&self`.
        model: Mutex<fastembed::TextEmbedding>,
        dim: usize,
        model_id: String,
        query_prefix: &'static str,
        passage_prefix: &'static str,
    }

    impl FastEmbedder {
        pub fn new(model: fastembed::EmbeddingModel, name: &str, dim: usize) -> Result<Self> {
            let cache_dir = crate::paths::weights_dir();
            let _ = std::fs::create_dir_all(&cache_dir);
            let opts = fastembed::TextInitOptions::new(model).with_cache_dir(cache_dir);
            let model = fastembed::TextEmbedding::try_new(opts)
                .context("initialise fastembed TextEmbedding")?;
            let (query_prefix, passage_prefix) = match name {
                "MultilingualE5Small" | "MultilingualE5Base" => ("query: ", "passage: "),
                _ => ("", ""),
            };
            Ok(Self {
                model: Mutex::new(model),
                dim,
                model_id: format!("fastembed:{name}"),
                query_prefix,
                passage_prefix,
            })
        }

        pub fn multilingual_small() -> Result<Self> {
            Self::new(
                fastembed::EmbeddingModel::MultilingualE5Small,
                "MultilingualE5Small",
                384,
            )
        }
        pub fn bge_small() -> Result<Self> {
            Self::new(
                fastembed::EmbeddingModel::BGESmallENV15,
                "BGESmallENV15",
                384,
            )
        }
        pub fn bge_m3() -> Result<Self> {
            Self::new(fastembed::EmbeddingModel::BGEM3, "BGE-M3", 1024)
        }

        fn lock(&self) -> std::sync::MutexGuard<'_, fastembed::TextEmbedding> {
            self.model.lock().unwrap_or_else(|e| e.into_inner())
        }
    }

    impl Embedder for FastEmbedder {
        fn dim(&self) -> usize {
            self.dim
        }
        fn model_id(&self) -> &str {
            &self.model_id
        }
        fn embed_documents(&self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
            let prefixed: Vec<String> = texts
                .iter()
                .map(|text| format!("{}{}", self.passage_prefix, text))
                .collect();
            let mut model = self.lock();
            let mut vectors = model
                .embed(prefixed, Some(16))
                .map_err(|e| anyhow!("fastembed: {e}"))?;
            for vector in &mut vectors {
                normalize(vector);
            }
            Ok(vectors)
        }
        fn embed_query(&self, text: &str) -> Result<Vec<f32>> {
            let input = vec![format!("{}{}", self.query_prefix, text)];
            let mut model = self.lock();
            let mut vectors = model
                .embed(input, Some(1))
                .map_err(|e| anyhow!("fastembed: {e}"))?;
            let mut vector = vectors
                .pop()
                .context("fastembed returned no query vector")?;
            normalize(&mut vector);
            Ok(vector)
        }
    }
}
