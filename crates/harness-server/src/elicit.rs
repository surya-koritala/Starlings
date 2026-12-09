//! Questions from MCP servers (elicitation), put to the user of the turn
//! whose tool call the server is serving.
//!
//! A question is a `user_question` server request of that turn, so it is
//! authorized, shown, redelivered and timed out like the model's own
//! `ask_user` questions. A turn whose client cannot show questions, or a
//! question that cannot be tied to one running turn, is cancelled: the
//! server is told nobody answered.

use std::sync::Arc;

use kernel::conversation::{ServerRequestAnswer, ServerRequestBody, TimeoutPolicy};
use kernel::mcp::elicitation::{
    coerce, question, ElicitationHandler, ElicitationOutcome, ElicitationRequest, FieldKind,
};

use crate::hub::ConversationHub;
use crate::turn::{Resolution, Turn};

/// The hub as the kernel's MCP elicitation handler.
pub(crate) struct HubElicitation(pub(crate) ConversationHub);

/// What the user typed to refuse a question.
fn refusal(text: &str) -> bool {
    matches!(
        text.trim().to_ascii_lowercase().as_str(),
        "decline" | "/decline" | "cancel" | "/cancel"
    )
}

impl HubElicitation {
    /// The running turn the request belongs to: the one it names, else (for
    /// a request tied to no turn) the only one running. A named turn that is
    /// no longer running gets no stand-in, so a question never reaches
    /// another conversation's user.
    fn turn(&self, request: &ElicitationRequest) -> Option<Arc<Turn>> {
        let running = self.0.running_turns();
        if let Some(named) = &request.turn {
            return running.iter().find(|turn| turn.id == *named).cloned();
        }
        match running.as_slice() {
            [only] => Some(only.clone()),
            _ => None,
        }
    }
}

#[async_trait::async_trait]
impl ElicitationHandler for HubElicitation {
    async fn elicit(&self, request: ElicitationRequest) -> ElicitationOutcome {
        match self.turn(&request) {
            Some(turn) => ask_on(&turn, self.0.question_timeout(), &request).await,
            None => ElicitationOutcome::Cancel,
        }
    }
}

/// Put `request` to the client of `turn`, one question per field.
async fn ask_on(
    turn: &Arc<Turn>,
    timeout: std::time::Duration,
    request: &ElicitationRequest,
) -> ElicitationOutcome {
    if !turn.client.user_questions {
        return ElicitationOutcome::Cancel;
    }
    let ask = |text: String, choices: Vec<String>| async move {
        let body = ServerRequestBody::UserQuestion {
            question: text,
            choices,
        };
        match turn
            .ask(body, timeout, TimeoutPolicy::ProceedUnanswered)
            .await
        {
            Resolution::Answered(ServerRequestAnswer::Answer { text }, _) => Some(text),
            _ => None,
        }
    };
    let mut content = serde_json::Map::new();
    if request.fields.is_empty() {
        // A confirmation with nothing to fill in.
        return match ask(
            question(request, None),
            vec!["accept".into(), "decline".into()],
        )
        .await
        {
            Some(answer) if answer.trim().eq_ignore_ascii_case("accept") => {
                ElicitationOutcome::Accept(content)
            }
            Some(_) => ElicitationOutcome::Decline,
            None => ElicitationOutcome::Cancel,
        };
    }
    for field in &request.fields {
        let choices = match (field.choices.is_empty(), field.kind) {
            (false, _) => field.choices.clone(),
            (true, FieldKind::Boolean) => vec!["yes".into(), "no".into()],
            (true, _) => Vec::new(),
        };
        let Some(answer) = ask(question(request, Some(field)), choices).await else {
            return ElicitationOutcome::Cancel;
        };
        if refusal(&answer) {
            return ElicitationOutcome::Decline;
        }
        if answer.trim().is_empty() {
            if field.required {
                return ElicitationOutcome::Decline;
            }
            continue;
        }
        match coerce(field, &answer) {
            Ok(value) => {
                content.insert(field.name.clone(), value);
            }
            // An answer that does not fit is not sent to the server.
            Err(_) => return ElicitationOutcome::Decline,
        }
    }
    ElicitationOutcome::Accept(content)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kernel::conversation::{ClientCapabilities, ConversationCaller, TurnMode, TurnOwner};
    use kernel::mcp::elicitation::ElicitationField;
    use std::time::Duration;

    fn turn(client: ClientCapabilities) -> Arc<Turn> {
        Arc::new(Turn::new(
            "t1".into(),
            "thread".into(),
            TurnMode::Direct,
            TurnOwner::System,
            client,
            64,
        ))
    }

    fn field(name: &str, kind: FieldKind, required: bool) -> ElicitationField {
        ElicitationField {
            name: name.into(),
            title: name.into(),
            description: String::new(),
            kind,
            choices: Vec::new(),
            required,
        }
    }

    fn request(fields: Vec<ElicitationField>) -> ElicitationRequest {
        ElicitationRequest {
            server: "git".into(),
            conversation: None,
            turn: Some("t1".into()),
            message: "Which branch?".into(),
            fields,
        }
    }

    /// Answer each question the turn raises with the next of `answers`;
    /// what was asked.
    async fn answering(turn: Arc<Turn>, answers: Vec<&'static str>) -> Vec<(String, Vec<String>)> {
        let mut asked = Vec::new();
        for answer in answers {
            let pending = loop {
                if let Some(pending) = turn.pending_requests().pop() {
                    break pending;
                }
                tokio::task::yield_now().await;
            };
            if let ServerRequestBody::UserQuestion { question, choices } = &pending.body {
                asked.push((question.clone(), choices.clone()));
            }
            turn.answer(
                &ConversationCaller::system(),
                &pending.request_id,
                ServerRequestAnswer::Answer {
                    text: answer.into(),
                },
            )
            .unwrap();
            while turn
                .pending_requests()
                .iter()
                .any(|open| open.request_id == pending.request_id)
            {
                tokio::task::yield_now().await;
            }
        }
        asked
    }

    #[tokio::test]
    async fn each_field_is_a_question_and_the_answers_are_typed() {
        let turn = turn(ClientCapabilities::interactive());
        let request = request(vec![
            field("branch", FieldKind::Text, true),
            field("depth", FieldKind::Integer, false),
            field("force", FieldKind::Boolean, false),
        ]);
        let user = tokio::spawn(answering(turn.clone(), vec!["main", "", "yes"]));
        let outcome = ask_on(&turn, Duration::from_secs(30), &request).await;
        let asked = user.await.unwrap();
        assert!(asked[0]
            .0
            .starts_with("MCP server 'git' asks: Which branch?"));
        assert!(asked[1].0.contains("optional"));
        assert_eq!(asked[2].1, ["yes", "no"]);
        let ElicitationOutcome::Accept(content) = outcome else {
            panic!("{outcome:?}");
        };
        assert_eq!(
            serde_json::Value::Object(content),
            serde_json::json!({"branch": "main", "force": true})
        );
    }

    #[tokio::test]
    async fn a_refusal_a_misfit_and_a_missing_client_do_not_reach_the_server() {
        let ask = |answers: Vec<&'static str>, fields| async move {
            let turn = turn(ClientCapabilities::interactive());
            let user = tokio::spawn(answering(turn.clone(), answers));
            let outcome = ask_on(&turn, Duration::from_secs(30), &request(fields)).await;
            user.await.unwrap();
            outcome
        };
        let branch = || vec![field("branch", FieldKind::Text, true)];
        assert_eq!(
            ask(vec!["decline"], branch()).await,
            ElicitationOutcome::Decline
        );
        assert_eq!(ask(vec![""], branch()).await, ElicitationOutcome::Decline);
        assert_eq!(
            ask(vec!["many"], vec![field("depth", FieldKind::Integer, true)]).await,
            ElicitationOutcome::Decline
        );
        // A confirmation without fields.
        assert_eq!(
            ask(vec!["accept"], Vec::new()).await,
            ElicitationOutcome::Accept(Default::default())
        );
        assert_eq!(
            ask(vec!["no"], Vec::new()).await,
            ElicitationOutcome::Decline
        );

        // A client that shows no questions, and nobody answering in time.
        let headless = turn(ClientCapabilities::default());
        assert_eq!(
            ask_on(&headless, Duration::from_secs(30), &request(branch())).await,
            ElicitationOutcome::Cancel
        );
        assert!(headless.pending_requests().is_empty());
        let silent = turn(ClientCapabilities::interactive());
        assert_eq!(
            ask_on(&silent, Duration::from_millis(20), &request(branch())).await,
            ElicitationOutcome::Cancel
        );
    }
}
