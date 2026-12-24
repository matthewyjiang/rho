//! A questionnaire's card: its questions, each with its answer once given.

use rho_protocol::display::{ToolCard, ToolCardStatus, ToolFact, ToolFamily, ToolHeader};
use rho_sdk::HostInputSource;
use serde_json::Value;

use crate::questionnaire::{parse_request, QuestionnaireResponse};

/// The card for a call with `arguments`; `answered` is what the model read
/// of the answers, once it did.
pub(super) fn card(arguments: &Value, answered: Option<&str>, status: ToolCardStatus) -> ToolCard {
    let Ok(request) = parse_request(arguments.clone()) else {
        return ToolCard::new(
            status,
            ToolFamily::Form,
            ToolHeader::call("questionnaire", None),
        );
    };
    let title = request.title.unwrap_or_else(|| "questionnaire".into());
    let mut card = ToolCard::new(
        status,
        ToolFamily::Form,
        ToolHeader::call("questionnaire", Some(title)),
    );
    // A session that asks without waiting reads no answers here.
    let response =
        answered.and_then(|content| serde_json::from_str::<QuestionnaireResponse>(content).ok());
    for (index, question) in request.questions.iter().enumerate() {
        let answer = response
            .iter()
            .flat_map(|response| &response.answers)
            .find(|answer| answer.id == question.id)
            .map(|answer| answer_text(&answer.answer))
            .filter(|answer| !answer.is_empty());
        let question = format!("{}. {}", index + 1, question.question);
        card.push_fact(ToolFact::Text {
            text: match answer {
                Some(answer) => format!("{question} → {answer}"),
                None => question,
            },
        });
    }
    // Only the user's own answers go without saying whose they are.
    let given_by = response.and_then(|response| match response.source {
        HostInputSource::User => None,
        HostInputSource::TimeoutFallback => Some("no answer in time"),
        _ => Some("answered by another agent"),
    });
    if let Some(given_by) = given_by {
        card.push_fact(ToolFact::Text {
            text: given_by.into(),
        });
    }
    card
}

fn answer_text(answer: &Value) -> String {
    match answer {
        Value::String(answer) => answer.clone(),
        Value::Array(answers) => answers
            .iter()
            .map(answer_text)
            .collect::<Vec<_>>()
            .join(", "),
        answer => answer.to_string(),
    }
}

#[cfg(test)]
#[path = "interactive_presenter_questionnaire_tests.rs"]
mod tests;
