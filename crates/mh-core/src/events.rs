use crate::agent::ModelRole;
use chrono::{DateTime, Utc};
use mh_android::{ActionCard, GuiAction, TodoItem};
use mh_model::{TokenUsage, ToolCall};
use mh_policy::{PolicyMode, RiskLevel};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SessionStatus {
    Running,
    Completed,
    Failed,
    Cancelled,
    MaxStepsReached,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TimestampedEvent {
    pub ts: DateTime<Utc>,
    pub session_id: String,
    #[serde(flatten)]
    pub event: HarnessEvent,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HarnessEvent {
    /// Fail closed if an event cannot be represented safely.
    Redacted,
    SessionStarted {
        task: String,
        model: String,
        mode: PolicyMode,
    },
    TurnStarted {
        turn_index: u32,
        task: String,
    },
    UserSteered {
        step: u32,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        steer_id: Option<String>,
    },
    SteerUndelivered {
        steer_id: String,
    },
    StepObserved {
        step: u32,
        foreground_package: String,
        foreground_activity: String,
        node_count: usize,
        state_hash: String,
        capture_ms: u64,
        ui_text: String,
        screenshot_file: Option<String>,
    },
    /// Transient streaming chunk from the LLM (broadcast live over SSE/WS, not persisted to JSONL).
    ModelDelta {
        step: u32,
        #[serde(skip_serializing_if = "Option::is_none")]
        reasoning_delta: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        content_delta: Option<String>,
    },
    ModelResponded {
        step: u32,
        content: Option<String>,
        reasoning: Option<String>,
        tool_calls: Vec<ToolCall>,
        usage: TokenUsage,
        latency_ms: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model_role: Option<ModelRole>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        route_reason: Option<String>,
    },
    RetryNotice {
        step: u32,
        attempt: u32,
        reason: String,
        wait_ms: u64,
    },
    ContextCompacted {
        step: u32,
        compacted_messages: usize,
        saved_chars: usize,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        compaction_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        strategy: Option<String>,
    },
    OutputSpilled {
        step: u32,
        tool_name: String,
        spill_id: String,
        total_chars: usize,
        total_lines: usize,
        inline_chars: usize,
    },
    MemoryUpdated {
        action: String, // "saved" | "deleted"
        memory_id: String,
        category: String,
        key: String,
    },
    SessionForked {
        parent_session_id: String,
        forked_from_step: u32,
    },
    ApprovalRequested {
        request_id: String,
        step: u32,
        kind: String, // "policy" | "ask_user"
        action: GuiAction,
        reason: String,
        risk: Option<RiskLevel>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        options: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scope_key: Option<String>,
    },
    ApprovalResolved {
        request_id: String,
        approved: bool,
        note: Option<String>,
        #[serde(default)]
        allow_session_scope: bool,
    },
    /// Emitted immediately before a physical screen touch action so overlays can dodge/ghost out of the way.
    ActionStarting {
        step: u32,
        action: GuiAction,
        norm_point: Option<(u16, u16)>,
    },
    ActionExecuted {
        step: u32,
        action: GuiAction,
        ok: bool,
        output: String,
        duration_ms: u64,
    },
    StuckWarning {
        step: u32,
        identical_count: u32,
    },
    SkillActivated {
        step: u32,
        skill_id: String,
        skill_name: String,
    },
    SkillCultivated {
        skill_id: String,
        skill_name: String,
        version: u32,
        action: String, // "created" | "evolved" | "lesson_added"
    },
    MacroStarted {
        skill_id: String,
        skill_name: String,
        total_steps: usize,
        auto_complete: bool,
    },
    MacroCompleted {
        skill_id: String,
        executed_steps: usize,
        total_steps: usize,
        auto_completed: bool,
        duration_ms: u64,
    },
    MacroFallback {
        skill_id: String,
        failed_step: usize,
        total_steps: usize,
        reason: String,
    },
    TodoUpdated {
        step: u32,
        items: Vec<TodoItem>,
        completed: usize,
        total: usize,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        active_title: Option<String>,
    },
    JobUpdated {
        job_id: String,
        kind: String,
        label: String,
        status: String,
        output_preview: String,
    },
    SubagentEvent {
        step: u32,
        subagent_session_id: String,
        status: String,
        model: String,
        profile: String,
        virtual_display: bool,
        summary: String,
    },
    SessionFinished {
        status: SessionStatus,
        summary: String,
        total_steps: u32,
        total_prompt_tokens: u64,
        total_cache_hit_tokens: u64,
        total_completion_tokens: u64,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        action_cards: Vec<ActionCard>,
    },
}

impl HarnessEvent {
    /// Streaming deltas and pre-touch notifications are transient live UI signals;
    /// skipping JSONL persistence keeps trajectories fast and compact.
    pub fn should_persist(&self) -> bool {
        !matches!(
            self,
            HarnessEvent::ModelDelta { .. } | HarnessEvent::ActionStarting { .. }
        )
    }
}
