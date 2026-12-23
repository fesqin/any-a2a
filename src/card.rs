use a2a_protocol_types::agent_card::{AgentCapabilities, AgentCard, AgentInterface, AgentSkill};
use a2a_protocol_types::security::{NamedSecuritySchemes, SecurityRequirement, SecurityScheme};
use serde_json::Value;

use crate::agent::AgentMetadata;
use crate::config::SkillConfig;

/// Build the A2A 1.0 agent card.
pub fn build_card(
    metadata: &AgentMetadata,
    name: &str,
    description: &str,
    skills: &[SkillConfig],
    url: &str,
    push_notifications: bool,
    auth_enabled: bool,
) -> AgentCard {
    let mut card = AgentCard::new(
        name,
        env!("CARGO_PKG_VERSION"),
        AgentInterface::jsonrpc(url),
    )
    .with_description(description)
    .with_interface(AgentInterface::rest(url));
    card.default_input_modes = metadata.input_modes.clone();
    card.default_output_modes = metadata.output_modes.clone();
    card.capabilities = AgentCapabilities::none()
        .with_streaming(metadata.streaming)
        .with_push_notifications(push_notifications);
    let skill_specs: Vec<SkillConfig> = if skills.is_empty() {
        vec![SkillConfig {
            id: "agent".to_owned(),
            name: name.to_owned(),
            description: description.to_owned(),
            tags: vec!["agent".to_owned()],
            examples: Vec::new(),
        }]
    } else {
        skills.to_vec()
    };
    for skill in skill_specs {
        let mut built =
            AgentSkill::new(skill.id, skill.name, skill.description).with_tags(skill.tags);
        if !skill.examples.is_empty() {
            built = built.with_examples(skill.examples);
        }
        card = card.with_skill(built);
    }
    if auth_enabled {
        let mut schemes = NamedSecuritySchemes::new();
        let scheme: SecurityScheme = serde_json::from_value(serde_json::json!({
            "httpAuthSecurityScheme": {"scheme": "bearer"}
        }))
        .expect("valid bearer scheme");
        schemes.insert("bearer".to_owned(), scheme);
        card.security_schemes = Some(schemes);
        let req: SecurityRequirement = serde_json::from_value(serde_json::json!({
            "schemes": {"bearer": {"list": []}}
        }))
        .expect("valid security requirement");
        card.security_requirements = Some(vec![req]);
    }
    card
}

/// Serialize a card for the well-known endpoints, adding legacy v0.3 fields.
pub fn card_json(card: &AgentCard, legacy_url: &str) -> Value {
    let mut value = serde_json::to_value(card).unwrap_or(Value::Null);
    if let Value::Object(map) = &mut value {
        map.entry("skills".to_owned())
            .or_insert_with(|| Value::Array(Vec::new()));
        map.insert("url".to_owned(), Value::String(legacy_url.to_owned()));
        map.insert(
            "preferredTransport".to_owned(),
            Value::String("JSONRPC".to_owned()),
        );
        map.insert(
            "protocolVersion".to_owned(),
            Value::String("1.0".to_owned()),
        );
    }
    value
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_card_with_legacy_fields_and_security() {
        let metadata = AgentMetadata {
            name: "x".into(),
            description: "y".into(),
            skills: vec![],
            input_modes: vec!["text".into(), "image/png".into()],
            output_modes: vec!["text".into()],
            streaming: true,
        };
        let card = build_card(
            &metadata,
            "My Agent",
            "Does things",
            &[],
            "http://localhost:9000/",
            true,
            true,
        );
        assert_eq!(card.default_input_modes, vec!["text", "image/png"]);
        assert_eq!(card.capabilities.push_notifications, Some(true));
        assert_eq!(card.capabilities.streaming, Some(true));
        assert!(card.security_schemes.is_some());
        let json = card_json(&card, "http://localhost:9000/");
        assert_eq!(json["url"], "http://localhost:9000/");
        assert_eq!(json["preferredTransport"], "JSONRPC");
        assert_eq!(json["protocolVersion"], "1.0");
        assert!(json["skills"].is_array());
        assert_eq!(json["supportedInterfaces"][0]["protocolBinding"], "JSONRPC");
    }
}
