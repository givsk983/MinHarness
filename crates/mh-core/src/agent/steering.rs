use super::AgentRunner;
use crate::events::HarnessEvent;
use mh_model::ChatMessage;
use tokio::sync::{mpsc, oneshot};

pub struct SteerMessage {
    pub text: String,
    id: Option<String>,
    outcome: Option<oneshot::Sender<bool>>,
}

impl SteerMessage {
    pub fn tracked(text: String, id: String) -> (Self, oneshot::Receiver<bool>) {
        let (outcome, result) = oneshot::channel();
        (
            Self {
                text,
                id: Some(id),
                outcome: Some(outcome),
            },
            result,
        )
    }
}

impl From<String> for SteerMessage {
    fn from(text: String) -> Self {
        Self {
            text,
            id: None,
            outcome: None,
        }
    }
}

impl From<&str> for SteerMessage {
    fn from(text: &str) -> Self {
        text.to_string().into()
    }
}

pub(super) enum Receiver {
    Plain(mpsc::UnboundedReceiver<String>),
    Tracked(mpsc::UnboundedReceiver<SteerMessage>),
}

impl Receiver {
    fn len(&self) -> usize {
        match self {
            Self::Plain(rx) => rx.len(),
            Self::Tracked(rx) => rx.len(),
        }
    }

    pub fn try_recv(&mut self) -> Option<SteerMessage> {
        match self {
            Self::Plain(rx) => rx.try_recv().ok().map(SteerMessage::from),
            Self::Tracked(rx) => rx.try_recv().ok(),
        }
    }

    pub(super) fn has_pending(&self) -> bool {
        self.len() > 0
    }

    pub fn close(&mut self) {
        match self {
            Self::Plain(rx) => rx.close(),
            Self::Tracked(rx) => rx.close(),
        }
    }
}

pub(super) fn prepare(
    receiver: &mut Option<Receiver>,
    messages: &mut Vec<ChatMessage>,
) -> Vec<SteerMessage> {
    let mut pending = Vec::new();
    if let Some(rx) = receiver {
        // Bound the drain to the queue snapshot so producers cannot starve a model call.
        for _ in 0..rx.len() {
            let Some(input) = rx.try_recv() else { break };
            let text = input.text.trim();
            if !text.is_empty() {
                messages.push(ChatMessage::user(format!(
                    "[User Steering Mid-Run]: {text}"
                )));
                pending.push(input);
            }
        }
    }
    pending
}

pub(super) async fn applied(
    runner: &AgentRunner,
    session_id: &str,
    step: u32,
    pending: Vec<SteerMessage>,
) {
    for input in pending {
        runner
            .emit(
                session_id,
                HarnessEvent::UserSteered {
                    step,
                    text: input.text.trim().to_string(),
                    steer_id: input.id,
                },
            )
            .await;
        if let Some(outcome) = input.outcome {
            let _ = outcome.send(true);
        }
    }
}

pub(super) async fn close(runner: &AgentRunner, session_id: &str, receiver: Option<Receiver>) {
    if let Some(mut rx) = receiver {
        rx.close();
        while let Some(input) = rx.try_recv() {
            undelivered(runner, session_id, input).await;
        }
    }
}

pub(super) async fn undelivered(runner: &AgentRunner, session_id: &str, input: SteerMessage) {
    if let Some(steer_id) = input.id {
        runner
            .emit(session_id, HarnessEvent::SteerUndelivered { steer_id })
            .await;
    }
    if let Some(outcome) = input.outcome {
        let _ = outcome.send(false);
    }
}
