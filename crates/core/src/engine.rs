//! Engine facade used by the macOS helper service and the CLI.
//!
//! Owns the tenant-scoped store, the embedder/tokenizer/LLM, settings, the
//! active session, full transcripts, the memory inspector queries, and asset
//! status/downloads.

use crate::agent::{AgentConfig, run_agent_streaming};
use crate::agent_events::{AgentEvent, ContextUsage, EventSink, NodeView, RunSummary, TurnOptions};
use crate::assets::{self, AssetProgress, AssetProgressPhase, AssetsStatus, DownloadAssetsRequest};
use crate::domain::{
    EdgeKind, HotBuffer, MemoryKind, MemoryNode, NodeFilter, Provenance, YearRange,
};
use crate::embed::{Embedder, HashEmbedder};
use crate::ids::{NodeId, SessionId, TenantId};
use crate::llm::{LlmClient, Usage};
use crate::model_catalog::ModelInfo;
use crate::model_tokenizers;
use crate::openai::{OpenAiCompatibleClient, OpenAiConfig};
use crate::retrieval::{self, RecallMode, RecallStats, RetrievalConfig, VectorCache, Via};
use crate::scratchpad;
use crate::settings::{
    DegradedReason, EmbedderKind, ResolvedPaths, Settings, SettingsPatch, SettingsSnapshot,
};
use crate::store::{Direction, MemoryStore, RedbStore, StoreError};
use crate::tokenizer::{CharEstimator, TiktokenCounter, TokenCounter};
use crate::transcript::{SessionInfo, SessionMeta, StoredTranscriptEntry, TranscriptEntry};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Instant;
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

const FAST_EMBEDDER_MODEL: &str = "MultilingualE5Small";

#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error("another turn is already running")]
    Busy,
    #[error("restart required: {0}")]
    RestartRequired(String),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("invalid request: {0}")]
    Invalid(String),
    #[error("unknown method: {0}")]
    UnknownMethod(String),
    #[error("store error: {0}")]
    Store(#[from] StoreError),
    #[error("llm error: {0}")]
    Llm(#[from] anyhow::Error),
    #[error("internal error: {0}")]
    Internal(String),
}

impl EngineError {
    pub fn code(&self) -> &'static str {
        match self {
            EngineError::Busy => "busy",
            EngineError::RestartRequired(_) => "restart_required",
            EngineError::NotFound(_) => "not_found",
            EngineError::Invalid(_) => "invalid_params",
            EngineError::UnknownMethod(_) => "unknown_method",
            EngineError::Store(_) => "store_error",
            EngineError::Llm(_) => "llm_error",
            EngineError::Internal(_) => "internal",
        }
    }

    pub fn retryable(&self) -> bool {
        matches!(self, EngineError::Llm(_))
    }
}

#[derive(Default)]
pub struct EngineOptions {
    pub tenant_name: Option<String>,
    pub data_dir: Option<PathBuf>,
    pub paths: Option<ResolvedPaths>,
    pub settings: Option<Settings>,
    pub store: Option<Arc<dyn MemoryStore>>,
    pub llm: Option<Arc<dyn LlmClient>>,
    pub embedder: Option<Arc<dyn Embedder>>,
    pub persist_settings: bool,
}

impl EngineOptions {
    pub fn persistent() -> Self {
        Self {
            persist_settings: true,
            ..Default::default()
        }
    }
    pub fn transient() -> Self {
        Self {
            persist_settings: false,
            ..Default::default()
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ChatRequest {
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<SessionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<Uuid>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct TranscriptRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<SessionId>,
    pub limit: Option<usize>,
    pub before_seq: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TranscriptPage {
    pub session: SessionInfo,
    pub entries: Vec<StoredTranscriptEntry>,
    pub has_more: bool,
}

/// Cursor into the merged, tenant-wide conversation timeline.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct ConversationCursor {
    pub created_at_ms: i64,
    pub session_id: SessionId,
    pub seq: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ConversationEntry {
    pub session_id: SessionId,
    pub seq: u64,
    pub entry: TranscriptEntry,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ConversationRequest {
    pub limit: Option<usize>,
    /// Return entries strictly older than this cursor.
    pub before: Option<ConversationCursor>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ConversationPage {
    pub entries: Vec<ConversationEntry>,
    pub has_more: bool,
    /// Cursor to pass as `before` for the next older page.
    pub oldest: Option<ConversationCursor>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct MemorySearchRequest {
    pub query: String,
    pub mode: Option<RecallMode>,
    pub year_range: Option<YearRange>,
    pub limit: Option<usize>,
    #[serde(default)]
    pub kinds: Vec<MemoryKind>,
    pub provenance: Option<Provenance>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MemoryHit {
    pub node: NodeView,
    pub score: f32,
    pub via: Vec<Via>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MemorySearchResponse {
    pub mode: RecallMode,
    pub query: String,
    pub year_range: Option<YearRange>,
    pub results: Vec<MemoryHit>,
    pub stats: RecallStats,
    pub truncated: bool,
    pub total_candidates: usize,
    pub counter_name: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MemoryNodeRequest {
    pub node_id: NodeId,
    pub direction: Option<Direction>,
    #[serde(default)]
    pub edge_kinds: Vec<EdgeKind>,
    pub neighbor_limit: Option<usize>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NeighborView {
    pub edge_kind: EdgeKind,
    pub weight: f32,
    pub direction: Direction,
    pub node: NodeView,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MemoryNodeResponse {
    pub node: NodeView,
    pub neighbors: Vec<NeighborView>,
    pub summarized_by: Vec<NodeView>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ListErasRequest {
    pub limit: Option<usize>,
    #[serde(default)]
    pub include_timeline: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EraView {
    pub era: NodeView,
    pub member_count: usize,
    pub member_ids: Vec<NodeId>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TimelineEntry {
    pub node: NodeView,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ListErasResponse {
    pub eras: Vec<EraView>,
    pub timeline: Vec<TimelineEntry>,
    pub undated_count: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ScratchpadResponse {
    pub version: u64,
    pub token_count: usize,
    pub budget_tokens: usize,
    pub sections: BTreeMap<String, String>,
    pub render: String,
    pub updated_at_ms: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StatsResponse {
    pub nodes: usize,
    pub edges: usize,
    pub vectors: usize,
    pub by_kind: BTreeMap<String, usize>,
    pub transcript_entries: usize,
    pub hot_buffer_tokens: usize,
    pub scratchpad_tokens: usize,
    pub scratchpad_budget: usize,
    pub last_usage: Option<Usage>,
    pub last_context: Option<ContextUsage>,
    pub assets: AssetsStatus,
    pub settings: SettingsSnapshot,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ModelsResponse {
    pub model: String,
    pub context_window: usize,
    pub suggested: Vec<String>,
    pub provider_models: Vec<String>,
    pub provider_error: Option<String>,
    pub tokenizers: Vec<crate::assets::TokenizerAssetStatus>,
    #[serde(default)]
    pub catalog: Vec<ModelInfo>,
}

/// Settings and runtime components captured together so a turn cannot observe
/// a half-applied model switch.
struct RuntimeSnapshot {
    settings: Settings,
    counter: Arc<dyn TokenCounter>,
    embedder: Arc<dyn Embedder>,
    llm: Arc<dyn LlmClient>,
}

pub struct Engine {
    tenant: TenantId,
    tenant_name: String,
    store: Arc<dyn MemoryStore>,
    embedder: RwLock<Arc<dyn Embedder>>,
    counter: RwLock<Arc<dyn TokenCounter>>,
    llm: RwLock<Arc<dyn LlmClient>>,
    settings: RwLock<Settings>,
    api_key: RwLock<Option<String>>,
    session: RwLock<SessionId>,
    paths: ResolvedPaths,
    persist_settings: bool,
    /// Serializes settings/components commits against a turn starting.
    settings_gate: Mutex<()>,
    /// A turn was in flight (or the recount failed) when the tokenizer changed.
    recount_pending: AtomicBool,
    vector_cache: Mutex<Option<VectorCache>>,
    chat_permit: Arc<Semaphore>,
    cancellations: Mutex<HashMap<Uuid, CancellationToken>>,
    last_usage: Mutex<Option<Usage>>,
    last_context: Mutex<Option<ContextUsage>>,
    degraded: Mutex<Vec<DegradedReason>>,
    started_at: Instant,
}

impl Engine {
    pub async fn open(options: EngineOptions) -> Result<Self, EngineError> {
        let paths = options.paths.unwrap_or_else(ResolvedPaths::resolve);
        let mut degraded = Vec::new();
        let mut settings = options
            .settings
            .unwrap_or_else(|| Settings::load(&paths.settings_path));
        let tenant_name = options
            .tenant_name
            .clone()
            .unwrap_or_else(|| settings.tenant_name.clone());
        settings.tenant_name = tenant_name.clone();
        settings.normalize();
        let tenant = TenantId::from_name(&tenant_name);

        let store = match options.store {
            Some(store) => store,
            None => {
                let data_dir = options
                    .data_dir
                    .clone()
                    .unwrap_or_else(|| paths.data_dir.clone());
                let path = data_dir.join(&tenant_name).join("db.redb");
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent)
                        .map_err(|error| EngineError::Internal(error.to_string()))?;
                }
                Arc::new(RedbStore::open(&path).map_err(EngineError::Store)?)
            }
        };

        let counter = build_counter(&settings, &paths, &mut degraded);
        let embedder = match options.embedder {
            Some(embedder) => embedder,
            None => build_embedder(settings.embedder, &mut degraded).await,
        };
        let llm = match options.llm {
            Some(llm) => llm,
            None => build_llm(&settings, None)?,
        };

        let session = settings.active_session_id.unwrap_or_else(SessionId::new);
        if store
            .get_session(tenant, session)
            .map_err(EngineError::Store)?
            .is_none()
        {
            store
                .put_session(&SessionMeta::new(tenant, session, crate::agent::now_ms()))
                .map_err(EngineError::Store)?;
        }
        settings.active_session_id = Some(session);
        if options.persist_settings {
            let _ = settings.save(&paths.settings_path);
        }

        Ok(Self {
            tenant,
            tenant_name,
            store,
            embedder: RwLock::new(embedder),
            counter: RwLock::new(counter),
            llm: RwLock::new(llm),
            settings: RwLock::new(settings),
            api_key: RwLock::new(None),
            session: RwLock::new(session),
            paths,
            persist_settings: options.persist_settings,
            settings_gate: Mutex::new(()),
            recount_pending: AtomicBool::new(false),
            vector_cache: Mutex::new(None),
            chat_permit: Arc::new(Semaphore::new(1)),
            cancellations: Mutex::new(HashMap::new()),
            last_usage: Mutex::new(None),
            last_context: Mutex::new(None),
            degraded: Mutex::new(degraded),
            started_at: Instant::now(),
        })
    }

    pub fn tenant(&self) -> TenantId {
        self.tenant
    }

    pub fn tenant_name(&self) -> &str {
        &self.tenant_name
    }

    pub fn session_id(&self) -> SessionId {
        *self
            .session
            .read()
            .unwrap_or_else(|error| error.into_inner())
    }

    pub fn started_at(&self) -> Instant {
        self.started_at
    }

    pub fn has_api_key(&self) -> bool {
        self.api_key
            .read()
            .unwrap_or_else(|error| error.into_inner())
            .is_some()
    }

    pub fn set_api_key(&self, key: Option<String>) -> Result<(), EngineError> {
        let _gate = self
            .settings_gate
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let settings = self.current_settings();
        let client = build_llm(&settings, key.clone())?;
        *self
            .api_key
            .write()
            .unwrap_or_else(|error| error.into_inner()) = key;
        *self.llm.write().unwrap_or_else(|error| error.into_inner()) = client;
        Ok(())
    }

    pub fn settings_snapshot(&self) -> SettingsSnapshot {
        let _gate = self
            .settings_gate
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let settings = self.current_settings();
        let counter = self.counter_arc();
        SettingsSnapshot {
            settings: settings.clone(),
            api_key_set: self.has_api_key(),
            resolved: self.paths.clone(),
            tokenizer_name: counter.name().to_string(),
            model_context_window: settings.context_window,
            degraded: self
                .degraded
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .clone(),
            default_bot_name: crate::prompt::DEFAULT_BOT_NAME.to_string(),
            default_system_prompt: crate::prompt::default_system_prompt(&settings.language)
                .to_string(),
            max_bot_name_chars: crate::prompt::MAX_BOT_NAME_CHARS,
            max_system_prompt_chars: crate::prompt::MAX_SYSTEM_PROMPT_CHARS,
        }
    }

    /// Applies a settings patch. A model change derives the context window and
    /// resets a registry tokenizer to `auto`, builds all components first, then
    /// commits them together. A turn already running keeps its cloned
    /// settings/counter/embedder/LLM; the change applies to the next turn.
    pub async fn update_settings(
        &self,
        patch: SettingsPatch,
    ) -> Result<SettingsSnapshot, EngineError> {
        let current = self.current_settings();
        if let Some(name) = &patch.tenant_name {
            if name != &self.tenant_name {
                return Err(EngineError::RestartRequired(
                    "tenant_name changes require a helper restart".to_string(),
                ));
            }
        }
        if let Some(prompt) = &patch.system_prompt {
            let length = prompt.chars().count();
            if length > crate::prompt::MAX_SYSTEM_PROMPT_CHARS {
                return Err(EngineError::Invalid(format!(
                    "system_prompt is too long ({length} characters; max {})",
                    crate::prompt::MAX_SYSTEM_PROMPT_CHARS
                )));
            }
        }
        let mut next = current.clone();
        patch.apply(&mut next);

        let model_changed = next.model != current.model;
        if model_changed {
            if patch.context_window.is_none() {
                next.context_window = model_tokenizers::default_context_window(&next.model);
            }
            if patch.tokenizer.is_none() && model_tokenizers::find_asset(&next.tokenizer).is_some()
            {
                next.tokenizer = "auto".to_string();
            }
            if patch.max_tokens.is_none() {
                next.max_tokens = clamp_max_tokens(next.max_tokens, next.context_window);
            }
        }

        let next_key = if patch.clear_api_key == Some(true) {
            None
        } else if let Some(key) = &patch.api_key {
            Some(key.clone())
        } else {
            self.api_key
                .read()
                .unwrap_or_else(|error| error.into_inner())
                .clone()
        };

        // A downloaded tokenizer needs a fresh parse even when the selection
        // itself did not change.
        let tokenizer_was_degraded = self
            .degraded
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .iter()
            .any(|reason| {
                matches!(
                    reason,
                    DegradedReason::TokenizerFallback { requested, .. }
                        if requested == &next.tokenizer
                )
            });
        let counter_changed = next.tokenizer != current.tokenizer
            || model_changed
            || (patch.tokenizer.is_some() && tokenizer_was_degraded);
        let mut degraded = Vec::new();
        let counter = if counter_changed {
            let next_for_counter = next.clone();
            let paths = self.paths.clone();
            let (counter, counter_degraded) = tokio::task::spawn_blocking(move || {
                let mut reasons = Vec::new();
                let counter = build_counter(&next_for_counter, &paths, &mut reasons);
                (counter, reasons)
            })
            .await
            .map_err(|error| EngineError::Internal(format!("tokenizer task failed: {error}")))?;
            degraded.extend(counter_degraded);
            counter
        } else {
            let counter = self.counter_arc();
            note_tokenizer_degradation(&next, counter.as_ref(), &mut degraded);
            counter
        };

        let (embedder, embedder_changed) = if next.embedder != current.embedder {
            (build_embedder(next.embedder, &mut degraded).await, true)
        } else {
            let embedder = self.embedder_arc();
            note_embedder_degradation(&next, embedder.as_ref(), &mut degraded);
            (embedder, false)
        };

        // Build everything before mutating so a failed build leaves the engine
        // on the previous, consistent snapshot.
        let llm = build_llm(&next, next_key.clone())?;

        {
            let _gate = self
                .settings_gate
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            *self
                .api_key
                .write()
                .unwrap_or_else(|error| error.into_inner()) = next_key;
            *self
                .counter
                .write()
                .unwrap_or_else(|error| error.into_inner()) = counter;
            if embedder_changed {
                *self
                    .embedder
                    .write()
                    .unwrap_or_else(|error| error.into_inner()) = embedder;
                *self
                    .vector_cache
                    .lock()
                    .unwrap_or_else(|error| error.into_inner()) = None;
            }
            *self.llm.write().unwrap_or_else(|error| error.into_inner()) = llm;
            *self
                .settings
                .write()
                .unwrap_or_else(|error| error.into_inner()) = next.clone();
            *self
                .degraded
                .lock()
                .unwrap_or_else(|error| error.into_inner()) = degraded;
        }
        if self.persist_settings {
            let _ = next.save(&self.paths.settings_path);
        }

        if counter_changed {
            if self.chat_permit.available_permits() == 0 {
                // The running turn holds the old counter and will append turns
                // counted with it; recount before the next permitted turn.
                self.recount_pending.store(true, Ordering::SeqCst);
            } else {
                let store = self.store.clone();
                let tenant = self.tenant;
                let session = self.session_id();
                let counter = self.counter_arc();
                let result = tokio::task::spawn_blocking(move || {
                    crate::memory::recount_hot_buffer(
                        store.as_ref(),
                        tenant,
                        session,
                        counter.as_ref(),
                        crate::agent::now_ms(),
                    )
                })
                .await;
                match result {
                    Ok(Ok(_)) => {}
                    Ok(Err(error)) => {
                        tracing::warn!(%error, "hot-buffer recount failed");
                        self.recount_pending.store(true, Ordering::SeqCst);
                    }
                    Err(error) => {
                        tracing::warn!(%error, "hot-buffer recount task failed");
                        self.recount_pending.store(true, Ordering::SeqCst);
                    }
                }
            }
        }
        Ok(self.settings_snapshot())
    }

    pub async fn chat(
        &self,
        request: ChatRequest,
        sink: &dyn EventSink,
    ) -> Result<RunSummary, EngineError> {
        let started = Instant::now();
        let permit = self
            .chat_permit
            .clone()
            .try_acquire_owned()
            .map_err(|_| EngineError::Busy)?;
        let session = request.session_id.unwrap_or_else(|| self.session_id());
        if self
            .store
            .get_session(self.tenant, session)
            .map_err(EngineError::Store)?
            .is_none()
        {
            self.store
                .put_session(&SessionMeta::new(
                    self.tenant,
                    session,
                    crate::agent::now_ms(),
                ))
                .map_err(EngineError::Store)?;
        }

        if self.recount_pending.swap(false, Ordering::SeqCst) {
            let snapshot = self.runtime_snapshot();
            let store = self.store.clone();
            let tenant = self.tenant;
            let counter = snapshot.counter;
            let result = tokio::task::spawn_blocking(move || {
                crate::memory::recount_hot_buffer(
                    store.as_ref(),
                    tenant,
                    session,
                    counter.as_ref(),
                    crate::agent::now_ms(),
                )
            })
            .await;
            match result {
                Ok(Ok(_)) => {}
                Ok(Err(error)) => {
                    tracing::warn!(%error, "hot-buffer recount failed");
                    self.recount_pending.store(true, Ordering::SeqCst);
                }
                Err(error) => {
                    tracing::warn!(%error, "hot-buffer recount task failed");
                    self.recount_pending.store(true, Ordering::SeqCst);
                }
            }
        }

        let snapshot = self.runtime_snapshot();
        let settings = snapshot.settings;
        let counter = snapshot.counter;
        let embedder = snapshot.embedder;
        let llm = snapshot.llm;

        let turn_id = request.turn_id.unwrap_or_else(Uuid::now_v7);
        let cancel = CancellationToken::new();
        self.cancellations
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(turn_id, cancel.clone());

        let recording = RecordingSink::new(
            sink,
            self.store.clone(),
            self.tenant,
            session,
            request.message.clone(),
            counter.clone(),
            settings.model.clone(),
        );
        let options = TurnOptions { turn_id, cancel };
        let cfg = AgentConfig {
            debug_tools: false,
            hot_max_tokens: usize::MAX,
            hot_keep_tokens: usize::MAX,
            result_content_chars: 800,
            context_window: settings.context_window,
            compact_at_ratio: settings.compact_at_ratio,
            compact_to_ratio: settings.compact_to_ratio,
            model: settings.model.clone(),
            system_prompt: crate::prompt::render_system_prompt(
                &settings.system_prompt,
                &settings.bot_name,
            ),
            ..Default::default()
        };

        let store = self.store.clone();
        let outcome = run_agent_streaming(
            store.as_ref(),
            embedder.as_ref(),
            counter.as_ref(),
            llm.as_ref(),
            self.tenant,
            session,
            &request.message,
            &cfg,
            options,
            &recording,
        )
        .await;

        self.cancellations
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&turn_id);
        *self
            .vector_cache
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = None;
        drop(permit);

        match outcome {
            Ok(outcome) => {
                *self
                    .last_usage
                    .lock()
                    .unwrap_or_else(|error| error.into_inner()) = outcome.last_usage;
                *self
                    .last_context
                    .lock()
                    .unwrap_or_else(|error| error.into_inner()) = Some(outcome.context_usage);
                let summary = recording.take_summary().unwrap_or_else(|| {
                    outcome.summary(
                        &cfg,
                        counter.as_ref(),
                        session,
                        started.elapsed().as_millis() as u64,
                        crate::agent::now_ms(),
                    )
                });
                Ok(summary)
            }
            Err(error) => Err(EngineError::Llm(error)),
        }
    }

    pub fn cancel(&self, turn_id: Uuid) -> bool {
        let guard = self
            .cancellations
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if let Some(token) = guard.get(&turn_id) {
            token.cancel();
            true
        } else {
            false
        }
    }

    pub fn transcript(&self, request: TranscriptRequest) -> Result<TranscriptPage, EngineError> {
        let session = request.session_id.unwrap_or_else(|| self.session_id());
        let limit = request.limit.unwrap_or(200).clamp(1, 500);
        let mut entries = self
            .store
            .transcript(self.tenant, session, limit + 1, request.before_seq)
            .map_err(EngineError::Store)?;
        let has_more = entries.len() > limit;
        if has_more {
            entries.remove(0);
        }
        let session_info = self
            .store
            .get_session(self.tenant, session)
            .map_err(EngineError::Store)?
            .map(|meta| meta.info())
            .unwrap_or_else(|| {
                SessionMeta::new(self.tenant, session, crate::agent::now_ms()).info()
            });
        Ok(TranscriptPage {
            session: session_info,
            entries,
            has_more,
        })
    }

    /// Reads every session for the tenant into one read-only chronological
    /// timeline. New turns still go to the active session; this is a display
    /// view so history survives the app's old per-session New Chat behavior.
    pub fn conversation(
        &self,
        request: ConversationRequest,
    ) -> Result<ConversationPage, EngineError> {
        let limit = request.limit.unwrap_or(100).clamp(1, 500);
        let sessions = self
            .store
            .list_sessions(self.tenant, usize::MAX)
            .map_err(EngineError::Store)?;
        let mut entries: Vec<ConversationEntry> = Vec::new();
        for meta in sessions {
            let stored = self
                .store
                .transcript(self.tenant, meta.session_id, usize::MAX, None)
                .map_err(EngineError::Store)?;
            entries.extend(stored.into_iter().map(|stored| ConversationEntry {
                session_id: meta.session_id,
                seq: stored.seq,
                entry: stored.entry,
            }));
        }
        entries.sort_by_key(|entry| (entry.entry.created_at_ms(), entry.session_id, entry.seq));
        if let Some(before) = request.before {
            let cursor = (before.created_at_ms, before.session_id, before.seq);
            entries.retain(|entry| {
                (entry.entry.created_at_ms(), entry.session_id, entry.seq) < cursor
            });
        }
        let has_more = entries.len() > limit;
        if has_more {
            let start = entries.len() - limit;
            entries = entries.split_off(start);
        }
        let oldest = entries.first().map(|entry| ConversationCursor {
            created_at_ms: entry.entry.created_at_ms(),
            session_id: entry.session_id,
            seq: entry.seq,
        });
        Ok(ConversationPage {
            entries,
            has_more,
            oldest,
        })
    }

    pub fn new_session(&self) -> Result<SessionInfo, EngineError> {
        let session = SessionId::new();
        let meta = SessionMeta::new(self.tenant, session, crate::agent::now_ms());
        self.store.put_session(&meta).map_err(EngineError::Store)?;
        *self
            .session
            .write()
            .unwrap_or_else(|error| error.into_inner()) = session;
        {
            let mut settings = self
                .settings
                .write()
                .unwrap_or_else(|error| error.into_inner());
            settings.active_session_id = Some(session);
            if self.persist_settings {
                let _ = settings.save(&self.paths.settings_path);
            }
        }
        Ok(meta.info())
    }

    pub fn clear_session(&self) -> Result<SessionInfo, EngineError> {
        let session = self.session_id();
        self.store
            .clear_transcript(self.tenant, session)
            .map_err(EngineError::Store)?;
        if let Some(buffer) = self
            .store
            .get_hot_buffer(self.tenant, session)
            .map_err(EngineError::Store)?
        {
            let mut empty = HotBuffer::empty(self.tenant, session);
            empty.version = buffer.version + 1;
            empty.updated_at_ms = crate::agent::now_ms();
            let _ = self
                .store
                .cas_hot_buffer(self.tenant, session, Some(buffer.version), &empty)
                .map_err(EngineError::Store)?;
        }
        Ok(self
            .store
            .get_session(self.tenant, session)
            .map_err(EngineError::Store)?
            .map(|meta| meta.info())
            .unwrap_or_else(|| {
                SessionMeta::new(self.tenant, session, crate::agent::now_ms()).info()
            }))
    }

    pub fn memory_search(
        &self,
        request: MemorySearchRequest,
    ) -> Result<MemorySearchResponse, EngineError> {
        let tenant = self.tenant;
        let now = crate::agent::now_ms();
        let mode = request.mode.unwrap_or(RecallMode::Focused);
        let limit = request
            .limit
            .unwrap_or(match mode {
                RecallMode::Focused => 8,
                RecallMode::Biography => 30,
            })
            .clamp(1, 50);
        let counter_name = self.counter_arc().name().to_string();

        if request.query.trim().is_empty() {
            let filter = NodeFilter {
                kinds: request.kinds.clone(),
                provenance: request.provenance,
                year_range: request.year_range,
            };
            let nodes = self
                .store
                .scan_nodes(tenant, &filter, limit)
                .map_err(EngineError::Store)?;
            let results = nodes
                .iter()
                .map(|node| MemoryHit {
                    node: NodeView::from_node(node, now),
                    score: 1.0,
                    via: Vec::new(),
                })
                .collect::<Vec<_>>();
            let total_candidates = results.len();
            return Ok(MemorySearchResponse {
                mode,
                query: request.query,
                year_range: request.year_range,
                results,
                stats: RecallStats::default(),
                truncated: false,
                total_candidates,
                counter_name,
            });
        }

        let embedder = self.embedder_arc();
        let mut cache_guard = self
            .vector_cache
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if cache_guard.is_none() {
            *cache_guard = Some(
                VectorCache::build(self.store.as_ref(), tenant)
                    .map_err(|error| EngineError::Internal(error.to_string()))?,
            );
        }
        let cache = cache_guard.as_ref().expect("vector cache");
        let response = match mode {
            RecallMode::Focused => retrieval::recall_focused(
                self.store.as_ref(),
                cache,
                embedder.as_ref(),
                tenant,
                &request.query,
                request.year_range,
                Some(limit),
                &RetrievalConfig::default(),
                now,
            )
            .map_err(EngineError::Llm)?,
            RecallMode::Biography => retrieval::recall_biography(
                self.store.as_ref(),
                embedder.as_ref(),
                tenant,
                &request.query,
                request.year_range,
                Some(limit),
                &RetrievalConfig::default(),
                now,
            )
            .map_err(EngineError::Llm)?,
        };
        let results = response
            .results
            .into_iter()
            .filter(|hit| {
                (request.kinds.is_empty() || request.kinds.contains(&hit.node.kind))
                    && request
                        .provenance
                        .map_or(true, |provenance| hit.node.provenance == provenance)
            })
            .map(|hit| MemoryHit {
                node: NodeView::from_node(&hit.node, now),
                score: hit.score,
                via: hit.via,
            })
            .collect::<Vec<_>>();
        let total_candidates = response.stats.seed_candidates;
        Ok(MemorySearchResponse {
            mode: response.mode,
            query: response.query,
            year_range: response.year_range,
            results,
            stats: response.stats,
            truncated: response.truncated,
            total_candidates,
            counter_name,
        })
    }

    pub fn memory_node(
        &self,
        request: MemoryNodeRequest,
    ) -> Result<MemoryNodeResponse, EngineError> {
        let tenant = self.tenant;
        let now = crate::agent::now_ms();
        let node = self
            .store
            .get_node(tenant, request.node_id)
            .map_err(EngineError::Store)?
            .ok_or_else(|| EngineError::NotFound(request.node_id.to_string()))?;
        let limit = request.neighbor_limit.unwrap_or(32).clamp(1, 64);
        let edges = self
            .store
            .neighbors(
                tenant,
                request.node_id,
                request.direction.unwrap_or(Direction::Both),
                &request.edge_kinds,
                limit,
            )
            .map_err(EngineError::Store)?;
        let mut neighbors = Vec::new();
        for edge in edges {
            let other = edge.other(request.node_id);
            if let Some(other_node) = self
                .store
                .get_node(tenant, other)
                .map_err(EngineError::Store)?
            {
                let direction = if edge.from == request.node_id {
                    Direction::Out
                } else {
                    Direction::In
                };
                neighbors.push(NeighborView {
                    edge_kind: edge.kind,
                    weight: edge.weight,
                    direction,
                    node: NodeView::from_node(&other_node, now),
                });
            }
        }
        let summarized = self
            .store
            .neighbors(
                tenant,
                request.node_id,
                Direction::In,
                &[EdgeKind::Summarizes],
                32,
            )
            .map_err(EngineError::Store)?;
        let mut summarized_by = Vec::new();
        for edge in summarized {
            if let Some(era) = self
                .store
                .get_node(tenant, edge.from)
                .map_err(EngineError::Store)?
            {
                summarized_by.push(NodeView::from_node(&era, now));
            }
        }
        Ok(MemoryNodeResponse {
            node: NodeView::from_node(&node, now),
            neighbors,
            summarized_by,
        })
    }

    pub fn list_eras(&self, request: ListErasRequest) -> Result<ListErasResponse, EngineError> {
        let tenant = self.tenant;
        let now = crate::agent::now_ms();
        let limit = request.limit.unwrap_or(64).clamp(1, 200);
        let eras = self
            .store
            .scan_nodes(
                tenant,
                &NodeFilter {
                    kinds: vec![MemoryKind::EraSummary],
                    ..Default::default()
                },
                limit,
            )
            .map_err(EngineError::Store)?;
        let mut era_views = Vec::new();
        for era in &eras {
            let members = self
                .store
                .neighbors(tenant, era.id, Direction::Out, &[EdgeKind::Summarizes], 64)
                .map_err(EngineError::Store)?;
            let member_ids: Vec<NodeId> = members.iter().map(|edge| edge.to).collect();
            era_views.push(EraView {
                era: NodeView::from_node(era, now),
                member_count: member_ids.len(),
                member_ids,
            });
        }

        let mut timeline = Vec::new();
        let mut undated_count = 0usize;
        if request.include_timeline {
            let nodes = self
                .store
                .scan_nodes(tenant, &NodeFilter::default(), 1_000_000)
                .map_err(EngineError::Store)?;
            let mut dated: Vec<&MemoryNode> = nodes
                .iter()
                .filter(|node| matches!(node.kind, MemoryKind::Episodic | MemoryKind::Biographical))
                .filter(|node| node.event_year.is_some())
                .collect();
            undated_count = nodes
                .iter()
                .filter(|node| {
                    matches!(node.kind, MemoryKind::Episodic | MemoryKind::Biographical)
                        && node.event_year.is_none()
                })
                .count();
            dated.sort_by_key(|node| (node.event_year, node.created_at_ms));
            timeline = dated
                .into_iter()
                .take(500)
                .map(|node| TimelineEntry {
                    node: NodeView::from_node(node, now),
                })
                .collect();
        }
        Ok(ListErasResponse {
            eras: era_views,
            timeline,
            undated_count,
        })
    }

    pub fn scratchpad(&self) -> Result<ScratchpadResponse, EngineError> {
        let pad = scratchpad::read(self.store.as_ref(), self.tenant)
            .map_err(|error| EngineError::Internal(error.to_string()))?;
        let render = pad.render();
        Ok(ScratchpadResponse {
            version: pad.version,
            token_count: pad.token_count,
            budget_tokens: scratchpad::SCRATCHPAD_BUDGET,
            sections: pad.sections,
            render,
            updated_at_ms: pad.updated_at_ms,
        })
    }

    pub fn stats(&self) -> Result<StatsResponse, EngineError> {
        let tenant = self.tenant;
        let stats = self.store.stats(tenant).map_err(EngineError::Store)?;
        let nodes = self
            .store
            .scan_nodes(tenant, &NodeFilter::default(), 1_000_000)
            .map_err(EngineError::Store)?;
        let mut by_kind = BTreeMap::new();
        for node in &nodes {
            *by_kind.entry(node.kind.as_str().to_string()).or_insert(0) += 1;
        }
        let session = self.session_id();
        let transcript_entries = self
            .store
            .get_session(tenant, session)
            .map_err(EngineError::Store)?
            .map(|meta| meta.entry_count)
            .unwrap_or(0);
        let hot_buffer_tokens = self
            .store
            .get_hot_buffer(tenant, session)
            .map_err(EngineError::Store)?
            .map(|buffer| buffer.token_count)
            .unwrap_or(0);
        let scratchpad_tokens = self
            .store
            .get_scratchpad(tenant)
            .map_err(EngineError::Store)?
            .map(|pad| pad.token_count)
            .unwrap_or(0);
        Ok(StatsResponse {
            nodes: stats.nodes,
            edges: stats.edges,
            vectors: stats.vectors,
            by_kind,
            transcript_entries,
            hot_buffer_tokens,
            scratchpad_tokens,
            scratchpad_budget: scratchpad::SCRATCHPAD_BUDGET,
            last_usage: *self
                .last_usage
                .lock()
                .unwrap_or_else(|error| error.into_inner()),
            last_context: *self
                .last_context
                .lock()
                .unwrap_or_else(|error| error.into_inner()),
            assets: self.assets_status(),
            settings: self.settings_snapshot(),
        })
    }

    pub async fn models(&self, probe: bool) -> ModelsResponse {
        let snapshot = self.runtime_snapshot();
        let settings = snapshot.settings;
        let mut provider_models = Vec::new();
        let mut metadata = Vec::new();
        let mut provider_error = None;
        if probe {
            let llm = snapshot.llm;
            let (models_result, metadata_result) =
                tokio::join!(llm.list_models(), llm.list_model_metadata());
            match models_result {
                Ok(models) => provider_models = models,
                Err(error) => provider_error = Some(error.to_string()),
            }
            match metadata_result {
                Ok(tags) => metadata = tags,
                Err(error) => {
                    if provider_models.is_empty() {
                        provider_error = Some(error.to_string());
                    } else {
                        tracing::debug!(%error, "Ollama model metadata unavailable");
                    }
                }
            }
        }
        let catalog = crate::model_catalog::build_catalog(
            &settings.model,
            settings.context_window,
            &provider_models,
            &metadata,
        );
        let assets = self.assets_status();
        ModelsResponse {
            model: settings.model,
            context_window: settings.context_window,
            suggested: vec![
                "beam:cloud".to_string(),
                "deepseek-v4.1-flash:cloud".to_string(),
                "deepseek-r1:8b".to_string(),
                "gemma3:4b".to_string(),
                "qwen2.5:7b".to_string(),
                "mistral:7b".to_string(),
                "llama3.2:3b".to_string(),
            ],
            provider_models,
            provider_error,
            tokenizers: assets.tokenizers,
            catalog,
        }
    }

    pub fn assets_status(&self) -> AssetsStatus {
        assets::status(&self.paths, FAST_EMBEDDER_MODEL)
    }

    pub async fn download_assets(
        &self,
        request: DownloadAssetsRequest,
        progress: &(dyn Fn(AssetProgress) + Send + Sync),
    ) -> Result<AssetsStatus, EngineError> {
        assets::download_tokenizers(
            &self.paths.tokenizers_dir,
            request.tokenizers.as_deref(),
            progress,
        )
        .await
        .map_err(|error| EngineError::Internal(error.to_string()))?;

        if request.weights {
            progress(AssetProgress {
                asset: "weights".to_string(),
                phase: AssetProgressPhase::Started,
                bytes_downloaded: 0,
                bytes_total: None,
                percent: None,
                message: Some("initialising the local embedder".to_string()),
            });
            match tokio::task::spawn_blocking(crate::embed::build_fast_embedder).await {
                Ok(Ok(embedder)) => {
                    let gate = self
                        .settings_gate
                        .lock()
                        .unwrap_or_else(|error| error.into_inner());
                    *self
                        .embedder
                        .write()
                        .unwrap_or_else(|error| error.into_inner()) = embedder;
                    *self
                        .vector_cache
                        .lock()
                        .unwrap_or_else(|error| error.into_inner()) = None;
                    self.degraded
                        .lock()
                        .unwrap_or_else(|error| error.into_inner())
                        .retain(|reason| {
                            !matches!(reason, DegradedReason::EmbedderFallback { .. })
                        });
                    {
                        let mut settings = self
                            .settings
                            .write()
                            .unwrap_or_else(|error| error.into_inner());
                        settings.embedder = EmbedderKind::Fast;
                        if self.persist_settings {
                            let _ = settings.save(&self.paths.settings_path);
                        }
                    }
                    drop(gate);
                    progress(AssetProgress {
                        asset: "weights".to_string(),
                        phase: AssetProgressPhase::Finished,
                        bytes_downloaded: 0,
                        bytes_total: None,
                        percent: Some(100.0),
                        message: None,
                    });
                }
                Ok(Err(error)) => {
                    progress(AssetProgress {
                        asset: "weights".to_string(),
                        phase: AssetProgressPhase::Failed,
                        bytes_downloaded: 0,
                        bytes_total: None,
                        percent: None,
                        message: Some(error.to_string()),
                    });
                    return Err(EngineError::Internal(error.to_string()));
                }
                Err(error) => {
                    return Err(EngineError::Internal(format!(
                        "embedder task failed: {error}"
                    )));
                }
            }
        }
        Ok(self.assets_status())
    }

    pub fn flush(&self) -> Result<(), EngineError> {
        self.store.flush().map_err(EngineError::Store)
    }

    fn current_settings(&self) -> Settings {
        self.settings
            .read()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }

    fn counter_arc(&self) -> Arc<dyn TokenCounter> {
        self.counter
            .read()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }

    fn embedder_arc(&self) -> Arc<dyn Embedder> {
        self.embedder
            .read()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }

    fn llm_arc(&self) -> Arc<dyn LlmClient> {
        self.llm
            .read()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }

    /// Captures settings and all runtime components under one gate so a turn
    /// never starts with, say, the new tokenizer but the old settings.
    fn runtime_snapshot(&self) -> RuntimeSnapshot {
        let _gate = self
            .settings_gate
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        RuntimeSnapshot {
            settings: self.current_settings(),
            counter: self.counter_arc(),
            embedder: self.embedder_arc(),
            llm: self.llm_arc(),
        }
    }
}

fn build_counter(
    settings: &Settings,
    paths: &ResolvedPaths,
    degraded: &mut Vec<DegradedReason>,
) -> Arc<dyn TokenCounter> {
    let counter = match model_tokenizers::load(
        &settings.tokenizer,
        Some(&settings.model),
        &paths.tokenizers_dir,
    ) {
        Ok(counter) => counter,
        Err(_) => {
            degraded.push(DegradedReason::TokenizerFallback {
                requested: settings.tokenizer.clone(),
                used: "tiktoken:o200k".to_string(),
            });
            let fallback: Arc<dyn TokenCounter> = match TiktokenCounter::o200k() {
                Ok(counter) => Arc::new(counter),
                Err(_) => Arc::new(CharEstimator),
            };
            fallback
        }
    };
    note_tokenizer_degradation(settings, counter.as_ref(), degraded);
    counter
}

fn note_tokenizer_degradation(
    settings: &Settings,
    counter: &dyn TokenCounter,
    degraded: &mut Vec<DegradedReason>,
) {
    if settings.tokenizer.eq_ignore_ascii_case("auto")
        && model_tokenizers::detect_from_model(&settings.model).is_none()
    {
        degraded.push(DegradedReason::ApproximateTokenizer {
            model: settings.model.clone(),
            used: counter.name().to_string(),
        });
    }
}

async fn build_embedder(
    kind: EmbedderKind,
    degraded: &mut Vec<DegradedReason>,
) -> Arc<dyn Embedder> {
    match kind {
        EmbedderKind::Hash => Arc::new(HashEmbedder::new(384)),
        EmbedderKind::Fast => {
            match tokio::task::spawn_blocking(crate::embed::build_fast_embedder).await {
                Ok(Ok(embedder)) => embedder,
                Ok(Err(error)) => {
                    degraded.push(DegradedReason::EmbedderFallback {
                        reason: error.to_string(),
                    });
                    Arc::new(HashEmbedder::new(384))
                }
                Err(error) => {
                    degraded.push(DegradedReason::EmbedderFallback {
                        reason: format!("embedder task failed: {error}"),
                    });
                    Arc::new(HashEmbedder::new(384))
                }
            }
        }
    }
}

fn note_embedder_degradation(
    settings: &Settings,
    embedder: &dyn Embedder,
    degraded: &mut Vec<DegradedReason>,
) {
    if matches!(settings.embedder, EmbedderKind::Fast) && embedder.model_id().starts_with("hash") {
        degraded.push(DegradedReason::EmbedderFallback {
            reason: "local embedder unavailable; using the hash fallback".to_string(),
        });
    }
}

fn clamp_max_tokens(max_tokens: u32, context_window: usize) -> u32 {
    if context_window == 0 {
        return max_tokens;
    }
    let ceiling = context_window.saturating_sub(1024).max(1);
    (max_tokens as usize).min(ceiling) as u32
}

fn build_llm(
    settings: &Settings,
    api_key: Option<String>,
) -> Result<Arc<dyn LlmClient>, EngineError> {
    let mut cfg = OpenAiConfig::new(settings.base_url.clone(), settings.model.clone());
    cfg.api_key = api_key;
    cfg.timeout_secs = settings.timeout_secs;
    cfg.max_tokens = Some(settings.max_tokens);
    cfg.temperature = settings.temperature;
    cfg.reasoning_effort = settings.reasoning_effort.clone();
    cfg.streaming = settings.streaming;
    Ok(Arc::new(
        OpenAiCompatibleClient::new(cfg).map_err(|error| EngineError::Llm(error))?,
    ))
}

#[derive(Default)]
struct RecordingState {
    reasoning: String,
    content: String,
    usage: Option<Usage>,
    tool_args: HashMap<String, serde_json::Value>,
    summary: Option<Box<RunSummary>>,
    done: bool,
}

struct RecordingSink<'a> {
    downstream: &'a dyn EventSink,
    store: Arc<dyn MemoryStore>,
    tenant: TenantId,
    session: SessionId,
    user_message: String,
    counter: Arc<dyn TokenCounter>,
    model: String,
    state: Mutex<RecordingState>,
}

impl<'a> RecordingSink<'a> {
    #[allow(clippy::too_many_arguments)]
    fn new(
        downstream: &'a dyn EventSink,
        store: Arc<dyn MemoryStore>,
        tenant: TenantId,
        session: SessionId,
        user_message: String,
        counter: Arc<dyn TokenCounter>,
        model: String,
    ) -> Self {
        Self {
            downstream,
            store,
            tenant,
            session,
            user_message,
            counter,
            model,
            state: Mutex::new(RecordingState::default()),
        }
    }

    fn append(&self, entry: TranscriptEntry) {
        if let Err(error) = self
            .store
            .append_transcript(self.tenant, self.session, &entry)
        {
            tracing::warn!(%error, "failed to append transcript entry");
        }
    }

    fn take_summary(&self) -> Option<RunSummary> {
        self.state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .summary
            .take()
            .map(|summary| *summary)
    }
}

impl EventSink for RecordingSink<'_> {
    fn emit(&self, event: AgentEvent) {
        match &event {
            AgentEvent::Started { user_turn_id, .. } => {
                self.append(TranscriptEntry::User {
                    id: *user_turn_id,
                    content: self.user_message.clone(),
                    token_count: self.counter.count(&self.user_message),
                    created_at_ms: crate::agent::now_ms(),
                });
            }
            AgentEvent::ReasoningDelta { text, .. } => {
                let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                state.reasoning.push_str(text);
            }
            AgentEvent::AssistantDelta { text, .. } => {
                let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                state.content.push_str(text);
            }
            AgentEvent::ToolCallStarted {
                call_id, arguments, ..
            } => {
                let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                state.tool_args.insert(call_id.clone(), arguments.clone());
            }
            AgentEvent::ToolCallFinished {
                call_id,
                name,
                ok,
                duration_ms,
                result,
                ..
            } => {
                let arguments = self
                    .state
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .tool_args
                    .remove(call_id)
                    .unwrap_or_else(|| serde_json::json!({}));
                self.append(TranscriptEntry::Tool {
                    id: Uuid::new_v4(),
                    call_id: call_id.clone(),
                    name: name.clone(),
                    arguments,
                    result: result.clone(),
                    ok: *ok,
                    duration_ms: *duration_ms,
                    created_at_ms: crate::agent::now_ms(),
                });
            }
            AgentEvent::Compaction {
                node,
                rolled_off,
                tokens_before,
                tokens_after,
                ..
            } => {
                self.append(TranscriptEntry::Compaction {
                    id: Uuid::new_v4(),
                    node_id: node.id,
                    rolled_off: *rolled_off,
                    tokens_before: *tokens_before,
                    tokens_after: *tokens_after,
                    created_at_ms: crate::agent::now_ms(),
                });
            }
            AgentEvent::Usage { usage, .. } => {
                let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                state.usage = Some(*usage);
            }
            AgentEvent::AssistantMessage { content, .. } => {
                let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                state.content = content.clone();
            }
            AgentEvent::Finished { summary, .. } => {
                let entry = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state.summary = Some(summary.clone());
                    if state.done {
                        None
                    } else {
                        state.done = true;
                        let content = summary
                            .final_answer
                            .clone()
                            .unwrap_or_else(|| state.content.clone());
                        let reasoning = if state.reasoning.is_empty() {
                            None
                        } else {
                            Some(state.reasoning.clone())
                        };
                        Some(TranscriptEntry::Assistant {
                            id: Uuid::new_v4(),
                            content: content.clone(),
                            reasoning,
                            token_count: self.counter.count(&content),
                            finish_reason: summary.finish_reason,
                            model: Some(self.model.clone()),
                            cancelled: false,
                            usage: state.usage,
                            created_at_ms: crate::agent::now_ms(),
                        })
                    }
                };
                if let Some(entry) = entry {
                    self.append(entry);
                }
            }
            AgentEvent::Cancelled { partial_text, .. } => {
                let entry = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    if state.done {
                        None
                    } else {
                        state.done = true;
                        let reasoning = if state.reasoning.is_empty() {
                            None
                        } else {
                            Some(state.reasoning.clone())
                        };
                        Some(TranscriptEntry::Assistant {
                            id: Uuid::new_v4(),
                            content: partial_text.clone(),
                            reasoning,
                            token_count: self.counter.count(partial_text),
                            finish_reason: None,
                            model: Some(self.model.clone()),
                            cancelled: true,
                            usage: state.usage,
                            created_at_ms: crate::agent::now_ms(),
                        })
                    }
                };
                if let Some(entry) = entry {
                    self.append(entry);
                }
            }
            AgentEvent::Error { code, message, .. } => {
                let entry = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    if state.done {
                        None
                    } else {
                        state.done = true;
                        Some(TranscriptEntry::Error {
                            id: Uuid::new_v4(),
                            code: code.clone(),
                            message: message.clone(),
                            created_at_ms: crate::agent::now_ms(),
                        })
                    }
                };
                if let Some(entry) = entry {
                    self.append(entry);
                }
            }
            _ => {}
        }
        self.downstream.emit(event);
    }
}
