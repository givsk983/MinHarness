use super::AgentRunner;
use crate::events::HarnessEvent;
use anyhow::Result;
use mh_android::{DisplayTarget, UiSnapshot};
use mh_model::{ChatMessage, MessageContent};
use tokio_util::sync::CancellationToken;

impl AgentRunner {
    pub(super) async fn observe_and_record(
        &self,
        session_id: &str,
        step: u32,
        sub_idx: u32,
        display_target: DisplayTarget,
        holds_display_lock: bool,
        cancel: &CancellationToken,
    ) -> Result<Option<UiSnapshot>> {
        self.observe_and_record_with_som(
            session_id,
            step,
            sub_idx,
            display_target,
            holds_display_lock,
            false,
            cancel,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn observe_and_record_with_som(
        &self,
        session_id: &str,
        step: u32,
        sub_idx: u32,
        display_target: DisplayTarget,
        holds_display_lock: bool,
        use_som: bool,
        cancel: &CancellationToken,
    ) -> Result<Option<UiSnapshot>> {
        let want_ss = use_som
            || self.cfg.capture_screenshots
            || self.cfg.enable_vision
            || !self.cfg.vision_model.trim().is_empty();
        let _gui_guard = if holds_display_lock {
            None
        } else {
            Some(tokio::select! {
                _ = cancel.cancelled() => return Ok(None),
                g = self.resource_locks.display_lock(display_target).lock() => g,
            })
        };
        let mut snap = tokio::select! {
            _ = cancel.cancelled() => return Ok(None),
            r = async {
                if use_som {
                    self.device.observe_som_on(display_target).await
                } else {
                    self.device.observe_on(display_target, want_ss).await
                }
            } => r?,
        };
        drop(_gui_guard);
        if self
            .policy
            .is_privacy_blocked_package(&snap.foreground_package)
        {
            snap = UiSnapshot::privacy_blocked(&snap.foreground_package);
        }
        let screenshot_file = if self.cfg.capture_screenshots && !snap.is_privacy_blocked() {
            if let Some(ref bytes) = snap.screenshot_png {
                self.store
                    .save_screenshot_ext(
                        session_id,
                        step,
                        sub_idx,
                        bytes,
                        snap.screenshot_mime_type(),
                    )
                    .await
                    .ok()
            } else {
                None
            }
        } else {
            None
        };

        let ui_text = self.sanitize_text_for_llm(snap.to_llm_text());

        self.emit(
            session_id,
            HarnessEvent::StepObserved {
                step,
                foreground_package: snap.foreground_package.clone(),
                foreground_activity: snap.foreground_activity.clone(),
                node_count: snap.nodes.len(),
                state_hash: snap.state_hash.clone(),
                capture_ms: snap.capture_ms,
                ui_text,
                screenshot_file,
            },
        )
        .await;

        Ok(Some(snap))
    }
}

pub(super) fn wrap_screen_observation(ui_text: &str) -> String {
    format!(
        "<screen_observation>\n{}\n</screen_observation>",
        ui_text.trim_end()
    )
}

pub(super) fn strip_images_for_checkpoint(messages: &[ChatMessage]) -> Vec<ChatMessage> {
    messages
        .iter()
        .map(|m| {
            let mut c = m.clone();
            if let Some(MessageContent::Parts(parts)) = &c.content {
                let text_only = parts
                    .iter()
                    .filter_map(|p| match p {
                        mh_model::ContentPart::Text { text } => Some(text.as_str()),
                        mh_model::ContentPart::ImageUrl { .. } => {
                            Some("[image omitted in checkpoint]")
                        }
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                c.content = Some(MessageContent::Text(text_only));
            }
            c
        })
        .collect()
}
