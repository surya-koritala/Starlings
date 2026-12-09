//! Elicitation: an MCP server asks the user for a few values
//! (`elicitation/create`).
//!
//! The server sends a message and a flat schema of primitive fields. The
//! kernel hands both to the host of the conversation that is calling the
//! server; the host asks its user, or declines when nobody is attached.

use serde_json::{json, Map, Value};

/// Most fields one request may ask for.
const MAX_FIELDS: usize = 16;

/// The kind of value a field takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldKind {
    Text,
    Number,
    Integer,
    Boolean,
}

/// One value a server asks for.
#[derive(Debug, Clone, PartialEq)]
pub struct ElicitationField {
    pub name: String,
    /// What to show: the schema's `title`, or the name.
    pub title: String,
    pub description: String,
    pub kind: FieldKind,
    /// The allowed values of an `enum` field.
    pub choices: Vec<String>,
    pub required: bool,
}

/// One `elicitation/create` request.
#[derive(Debug, Clone, PartialEq)]
pub struct ElicitationRequest {
    pub server: String,
    /// The agent, conversation and turn whose tool call the server is
    /// serving. Unset when the request could not be tied to exactly one
    /// call; such a request is never put to anyone.
    pub agent: Option<uuid::Uuid>,
    pub conversation: Option<String>,
    pub turn: Option<String>,
    /// The server's message. Untrusted text, made inert for a terminal.
    pub message: String,
    pub fields: Vec<ElicitationField>,
}

/// What the user decided.
#[derive(Debug, Clone, PartialEq)]
pub enum ElicitationOutcome {
    /// The values, by field name.
    Accept(Map<String, Value>),
    /// The user refused.
    Decline,
    /// Nobody answered (no user attached, a timeout, an interrupted turn).
    Cancel,
}

/// Puts a server's question to the user of a conversation.
#[async_trait::async_trait]
pub trait ElicitationHandler: Send + Sync {
    async fn elicit(&self, request: ElicitationRequest) -> ElicitationOutcome;
}

/// Read the parameters of `elicitation/create`.
pub(crate) fn parse(
    server: &str,
    scope: (Option<uuid::Uuid>, Option<String>, Option<String>),
    params: &Value,
) -> Result<ElicitationRequest, String> {
    let text = |value: Option<&Value>, limit: usize| -> String {
        super::printable(value.and_then(Value::as_str).unwrap_or_default())
            .chars()
            .take(limit)
            .collect()
    };
    let schema = params.get("requestedSchema").unwrap_or(&Value::Null);
    let required: Vec<&str> = schema
        .get("required")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let mut fields = Vec::new();
    for (name, property) in schema
        .get("properties")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
    {
        let kind = match property.get("type").and_then(Value::as_str) {
            Some("string") | None => FieldKind::Text,
            Some("number") => FieldKind::Number,
            Some("integer") => FieldKind::Integer,
            Some("boolean") => FieldKind::Boolean,
            Some(other) => return Err(format!("field '{name}' has unsupported type '{other}'")),
        };
        let title = text(property.get("title"), 120);
        fields.push(ElicitationField {
            name: name.chars().take(120).collect(),
            title: if title.is_empty() {
                super::printable(name).chars().take(120).collect()
            } else {
                title
            },
            description: text(property.get("description"), 500),
            kind,
            choices: property
                .get("enum")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .take(32)
                .map(|choice| super::printable(choice).chars().take(200).collect())
                .collect(),
            required: required.contains(&name.as_str()),
        });
    }
    if fields.len() > MAX_FIELDS {
        return Err(format!("elicitation takes at most {MAX_FIELDS} fields"));
    }
    Ok(ElicitationRequest {
        server: server.to_string(),
        agent: scope.0,
        conversation: scope.1,
        turn: scope.2,
        message: text(params.get("message"), 2000),
        fields,
    })
}

/// The value `answer` gives `field`, or why it does not fit.
pub fn coerce(field: &ElicitationField, answer: &str) -> Result<Value, String> {
    let answer = answer.trim();
    if !field.choices.is_empty() {
        return field
            .choices
            .iter()
            .find(|choice| choice.eq_ignore_ascii_case(answer))
            .map(|choice| json!(choice))
            .ok_or_else(|| {
                format!(
                    "'{}' takes one of: {}",
                    field.title,
                    field.choices.join(", ")
                )
            });
    }
    match field.kind {
        FieldKind::Text => Ok(json!(answer)),
        FieldKind::Boolean => match answer.to_ascii_lowercase().as_str() {
            "true" | "yes" | "y" | "1" => Ok(json!(true)),
            "false" | "no" | "n" | "0" => Ok(json!(false)),
            _ => Err(format!("'{}' takes yes or no", field.title)),
        },
        FieldKind::Integer => answer
            .parse::<i64>()
            .map(|number| json!(number))
            .map_err(|_| format!("'{}' takes a whole number", field.title)),
        FieldKind::Number => answer
            .parse::<f64>()
            .ok()
            .filter(|number| number.is_finite())
            .map(|number| json!(number))
            .ok_or_else(|| format!("'{}' takes a number", field.title)),
    }
}

/// The question that asks for `field` of `request`.
pub fn question(request: &ElicitationRequest, field: Option<&ElicitationField>) -> String {
    let mut text = format!("MCP server '{}' asks: {}", request.server, request.message);
    if let Some(field) = field {
        text.push_str(&format!("\n{}", field.title));
        if !field.description.is_empty() {
            text.push_str(&format!(" ({})", field.description));
        }
        if !field.required {
            text.push_str(" [optional: leave empty to skip]");
        }
    }
    text
}

/// The `elicitation/create` result for `outcome`.
pub(crate) fn result(outcome: ElicitationOutcome) -> Value {
    match outcome {
        ElicitationOutcome::Accept(content) => json!({"action": "accept", "content": content}),
        ElicitationOutcome::Decline => json!({"action": "decline"}),
        ElicitationOutcome::Cancel => json!({"action": "cancel"}),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_schema_becomes_fields_and_answers_are_coerced() {
        let params = json!({
            "message": "Which \u{1b}[31mbranch?",
            "requestedSchema": {"type": "object", "required": ["branch"], "properties": {
                "branch": {"type": "string", "title": "Branch", "enum": ["main", "dev"]},
                "depth": {"type": "integer", "description": "commits"},
                "force": {"type": "boolean"},
                "ratio": {"type": "number"},
            }},
        });
        let request = parse("git", (None, Some("c1".into()), Some("t1".into())), &params).unwrap();
        assert!(!request.message.contains('\u{1b}'));
        assert_eq!(request.turn.as_deref(), Some("t1"));
        let field = |name: &str| request.fields.iter().find(|f| f.name == name).unwrap();
        assert!(field("branch").required && !field("depth").required);
        assert_eq!(coerce(field("branch"), " DEV ").unwrap(), json!("dev"));
        assert!(coerce(field("branch"), "other").is_err());
        assert_eq!(coerce(field("depth"), "3").unwrap(), json!(3));
        assert!(coerce(field("depth"), "3.5").is_err());
        assert_eq!(coerce(field("force"), "yes").unwrap(), json!(true));
        assert!(coerce(field("force"), "maybe").is_err());
        assert_eq!(coerce(field("ratio"), "0.5").unwrap(), json!(0.5));
        assert!(question(&request, Some(field("depth"))).contains("optional"));
        assert!(parse(
            "git",
            (None, None, None),
            &json!({"requestedSchema": {"properties": {"a": {"type": "object"}}}})
        )
        .is_err());
    }

    #[test]
    fn outcomes_use_the_protocol_actions() {
        let mut content = Map::new();
        content.insert("a".into(), json!(1));
        assert_eq!(
            result(ElicitationOutcome::Accept(content)),
            json!({"action": "accept", "content": {"a": 1}})
        );
        assert_eq!(result(ElicitationOutcome::Decline)["action"], "decline");
        assert_eq!(result(ElicitationOutcome::Cancel)["action"], "cancel");
    }
}
