use chrono::{DateTime, Utc};
use mh_android::GuiAction;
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
    SessionStarted {
        task: String,
        model: String,
        mode: PolicyMode,
    },
    TurnStarted {
        turn_index: u32,
        task: String,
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
    },
    ApprovalRequested {
        request_id: String,
        step: u32,
        kind: String, // "policy" | "ask_user"
        action: GuiAction,
        reason: String,
        risk: Option<RiskLevel>,
    },
    ApprovalResolved {
        request_id: String,
        approved: bool,
        note: Option<String>,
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
    SessionFinished {
        status: SessionStatus,
        summary: String,
        total_steps: u32,
        total_prompt_tokens: u64,
        total_cache_hit_tokens: u64,
        total_completion_tokens: u64,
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
