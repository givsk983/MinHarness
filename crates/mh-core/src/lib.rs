pub mod agent;
pub mod analytics;
pub mod compaction;
pub mod events;
pub mod jobs;
pub mod mcp_client;
pub mod memory;
mod privacy;
pub mod profile;
pub mod skill_macro;
pub mod skills;
pub mod spill;
pub mod ssh_hosts;
pub mod subagent;
pub mod tools;
pub mod trajectory;
pub mod web_tools;

pub use agent::{
    is_cloud_unavailable_error, model_likely_supports_vision, AgentConfig, AgentRunResult,
    AgentRunner, ApprovalBroker, ApprovalOutcome, CloudHealthTracker, DeviceResourceLocks,
    LocalFallbackConfig, LocalHealthCache, LocalHealthStatus, ModelRole, ObserveMode,
    PendingApproval, RunOptions, SteerMessage, TaskAttachment,
};
pub use analytics::{
    builtin_model_rates, compute_analytics_report, resolve_model_rate, resolve_usage_rate,
    AnalyticsOverview, AnalyticsReport, AnalyticsWindow, DailyUsageBucket, ModelRate,
    ModelUsageBreakdown, PricingConfig, PricingStore, ProfileUsageBreakdown, RoleUsageBreakdown,
    SchedulerUsageInput, SchedulerUsageSummary, TopSessionCost,
};
pub use compaction::{
    compact_messages_deterministic, compact_messages_with_model, compact_session_state,
    CompactionOutcome,
};
pub use events::{HarnessEvent, SessionStatus, TimestampedEvent};
pub use jobs::{JobManager, JobSnapshot, JobState};
pub use mcp_client::{
    effective_group_label, is_tool_allowed, McpClientStore, McpHttpTransport, McpProbeReport,
    McpRemoteTool, McpServerConfig,
};
pub use memory::{
    render_for_turn_preamble, ConsolidationResult, MemoryCategory, MemoryEntry,
    MemoryMaintenanceReport, MemoryStore, SaveMemoryInput,
};
pub use profile::HarnessProfile;
pub use skill_macro::{
    crystallize_macro_from_events, resolve_selector, validate_and_audit_macro, ElementSelector,
    MacroAction, MacroStep, ResolvedTarget, SkillMacro,
};
pub use skills::{
    render_catalog_for_prompt, render_skill_for_agent, SaveSkillInput, Skill, SkillCultivator,
    SkillLesson, SkillMeta, SkillRevision, SkillStage, SkillStore,
};
pub use spill::{SpillStore, SpillSummary};
pub use ssh_hosts::{
    build_ssh_args, format_ssh_exec_output, validate_and_normalize_host, SshExecResult,
    SshHostConfig, SshHostStore, SshProbeReport, SshTransport, SystemSshTransport,
};
pub use subagent::{build_child_agent_config, ModelFactory, MAX_SUBAGENT_DEPTH};
pub use tools::{
    build_gui_tools, build_gui_tools_full, build_gui_tools_with_caps, build_gui_tools_with_dev,
    build_tools_for_profile, build_tools_with_flags, parse_tool_call, ToolBuildFlags,
};
pub use trajectory::{
    ConversationState, SessionMeta, StepCheckpoint, TrajectoryAudit, TrajectoryStore,
};
pub use web_tools::WebSearchConfig;
