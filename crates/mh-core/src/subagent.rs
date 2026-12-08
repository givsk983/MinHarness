use crate::agent::AgentConfig;
use crate::profile::HarnessProfile;
use anyhow::Result;
use mh_model::ModelProvider;
use std::sync::Arc;

pub const MAX_SUBAGENT_DEPTH: u8 = 1;

/// Optional model factory allowing a parent `AgentRunner` to spin up a child model
/// (e.g., routing background subagent work to a faster/cheaper Flash model).
pub type ModelFactory = Arc<dyn Fn(&str) -> Result<Arc<dyn ModelProvider>> + Send + Sync>;

/// Build a bounded child `AgentConfig` for one-shot subagent delegation (`@deepseek-ai/dsh-subagent`).
pub fn build_child_agent_config(
    parent: &AgentConfig,
    profile: HarnessProfile,
    max_steps: Option<u32>,
) -> AgentConfig {
    let mut child = parent.clone();
    child.profile = profile;
    child.subagent_depth = parent.subagent_depth.saturating_add(1);
    child.max_steps = max_steps.unwrap_or(12).clamp(1, 25);
    child.planner_model.clear();
    child.executor_model.clear();
    child
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn child_config_increments_depth_and_clamps_steps() {
        let parent = AgentConfig {
            max_steps: 60,
            subagent_depth: 0,
            ..Default::default()
        };
        let child = build_child_agent_config(&parent, HarnessProfile::GuiMinimal, Some(99));
        assert_eq!(child.subagent_depth, 1);
        assert_eq!(child.max_steps, 25);
        assert_eq!(child.profile, HarnessProfile::GuiMinimal);
    }
}
