//! Transport only. The packet spec remains the local contract and the
//! provider's schema dialect never participates in authorization.
use super::*;
use crate::config::ProviderConfig;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum WireFormat {
    #[default]
    Legacy,
    ResponsesStrictV1,
}

impl WireFormat {
    pub(crate) fn for_profile(profile: &ProviderConfig) -> Self {
        if profile.strict_review() {
            Self::ResponsesStrictV1
        } else {
            Self::Legacy
        }
    }

    pub(super) fn legacy(&self) -> bool {
        *self == Self::Legacy
    }

    // Only the isolated reviewer can request this transport. The ordinary
    // provider builder continues to encode author and Chat tools unchanged.
    pub(crate) async fn complete(
        self,
        provider: &crate::provider::Provider,
        packet: &Packet,
        history: &[Value],
        events: &tokio::sync::mpsc::UnboundedSender<crate::provider::Event>,
        cancel: &tokio_util::sync::CancellationToken,
        terminal: &mut crate::provider::Terminal,
    ) -> Result<Completion> {
        let mut request = provider.request_body(&packet.policy(), history, &[self.spec(packet)]);
        if provider.require_review_tool() {
            request["tool_choice"] = json!("required");
        }
        if !self.legacy() {
            let tool = request
                .pointer_mut("/tools/0")
                .context("Strict grounding review requires tool support")?;
            tool["strict"] = json!(true);
        }
        provider.send_observed(request, events, cancel, terminal).await.map_err(|error| {
            if error.downcast_ref::<crate::provider::HttpRejection>().is_some_and(|r|r.invalid_request()) {
                let mut hint=String::from("Grounding review rejected. Check endpoint support.");
                if provider.require_review_tool(){hint.push_str(" For gateways without required tool choice set require_review_tool = false.");}
                if !self.legacy(){hint.push_str(" For incompatible schemas set strict_grounding_review = false.");}
                error.context(hint)
            } else { error }
        })
    }

    fn spec(self, packet: &Packet) -> ToolSpec {
        let mut tool = packet.spec();
        if !self.legacy() {
            strict_schema(&mut tool.parameters);
            tool.description.push_str(tool_text!(review.strict_suffix));
        }
        tool
    }

    #[cfg(test)]
    pub(super) fn decode(self, packet: &Packet, value: Value) -> Result<Review> {
        self.decode_for(packet, value, Interpretation::Current)
    }
    pub(super) fn decode_for(
        self,
        packet: &Packet,
        mut value: Value,
        policy: Interpretation,
    ) -> Result<Review> {
        let schema = self.spec(packet).parameters;
        let validator = tools::argument_validator(&schema)?;
        if let Err(error) = validator.validate(&value) {
            let location = protocol::Location::Schema(
                error.schema_path.to_string().chars().take(128).collect(),
            );
            let detail = anyhow::anyhow!(
                "Tool arguments fail schema validation at {}: {}",
                error.instance_path,
                error
            );
            drop(error);
            return Err(protocol::diagnose(packet, &validator, value, self, policy)
                .unwrap_or_else(|| detail.context(location).context(ReviewFailure::Schema)));
        }
        self.canonicalize(packet, &mut value)
            .context(ReviewFailure::Schema)?;
        check_review(packet, value, policy)
    }

    pub(super) fn canonicalize(self, packet: &Packet, value: &mut Value) -> Result<()> {
        if !self.legacy() {
            let canonical = packet.spec().parameters;
            omit_optional_nulls(&canonical, value);
            tools::validate_arguments(&canonical, value)?;
        }
        if matches!(
            packet.authoring_version,
            Some(12 | 13 | 14 | 15 | 16 | 17 | STANDARD_VERSION)
        ) {
            findings::normalize_reasons(packet, value)?;
        } else {
            packet.contract.normalize(value)?;
        }
        Ok(())
    }
}

// Responses Structured Outputs requires every property, including nested
// fields. Keep uniqueness and string length checks in the canonical validator.
fn strict_schema(schema: &mut Value) {
    let object = schema.as_object_mut().expect("review schema node");
    for key in ["uniqueItems", "minLength", "maxLength"] {
        object.remove(key);
    }
    if let Some(options) = object.get_mut("anyOf").and_then(Value::as_array_mut) {
        for option in options {
            strict_schema(option);
        }
    }
    if let Some(items) = object.get_mut("items") {
        strict_schema(items);
    }
    let required = schema["required"].clone();
    if let Some(properties) = schema.get_mut("properties").and_then(Value::as_object_mut) {
        for (name, child) in properties.iter_mut() {
            strict_schema(child);
            if !is_required(&required, name) {
                *child = json!({"anyOf":[child,{"type":"null"}]});
            }
        }
        schema["required"] = json!(properties.keys().collect::<Vec<_>>());
        schema["additionalProperties"] = json!(false);
    }
}

fn is_required(required: &Value, name: &str) -> bool {
    required
        .as_array()
        .is_some_and(|keys| keys.iter().any(|k| k == name))
}

fn omit_optional_nulls(schema: &Value, value: &mut Value) {
    if let Some(items) = value.as_array_mut() {
        for item in items {
            omit_optional_nulls(&schema["items"], item);
        }
    }
    if let Some(fields) = value.as_object_mut() {
        fields.retain(|name, child| {
            let Some(spec) = schema["properties"].get(name) else {
                return true;
            };
            if child.is_null() && !is_required(&schema["required"], name) {
                return false;
            }
            omit_optional_nulls(spec, child);
            true
        });
    }
}

impl Contract {
    /// Read the original argument string before any schema or repair projection.
    /// Keep the decoder that issued a historical document receipt.
    pub(super) fn arguments(self, raw: &str) -> serde_json::Result<Value> {
        match self {
            Self::Original | Self::DocumentV2 => serde_json::from_str(raw),
            Self::DocumentV3 => serde_json::from_str::<Unique>(raw).map(|v| v.0),
        }
    }
}

// Value's default map visitor overwrites earlier members. Check decoded names
// within each object, including evidence inside arrays and escaped spellings.
struct Unique(Value);

impl<'de> Deserialize<'de> for Unique {
    fn deserialize<D: serde::Deserializer<'de>>(reader: D) -> std::result::Result<Self, D::Error> {
        use serde::de::{Error, MapAccess, SeqAccess, Visitor};
        struct MemberVisitor;
        impl<'de> Visitor<'de> for MemberVisitor {
            type Value = Value;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("JSON with unique object members")
            }
            fn visit_map<M: MapAccess<'de>>(
                self,
                mut map: M,
            ) -> std::result::Result<Value, M::Error> {
                let mut fields = serde_json::Map::new();
                while let Some(key) = map.next_key::<String>()? {
                    if fields.contains_key(&key) {
                        return Err(M::Error::custom("duplicate review object member"));
                    }
                    fields.insert(key, map.next_value::<Unique>()?.0);
                }
                Ok(Value::Object(fields))
            }
            fn visit_seq<S: SeqAccess<'de>>(
                self,
                mut seq: S,
            ) -> std::result::Result<Value, S::Error> {
                let mut items = Vec::new();
                while let Some(Unique(value)) = seq.next_element()? {
                    items.push(value);
                }
                Ok(Value::Array(items))
            }
            fn visit_unit<E>(self) -> std::result::Result<Value, E> {
                Ok(Value::Null)
            }
            fn visit_bool<E>(self, v: bool) -> std::result::Result<Value, E> {
                Ok(v.into())
            }
            fn visit_str<E>(self, v: &str) -> std::result::Result<Value, E> {
                Ok(v.into())
            }
            fn visit_u64<E>(self, v: u64) -> std::result::Result<Value, E> {
                Ok(v.into())
            }
            fn visit_i64<E>(self, v: i64) -> std::result::Result<Value, E> {
                Ok(v.into())
            }
            fn visit_f64<E>(self, v: f64) -> std::result::Result<Value, E> {
                Ok(v.into())
            }
        }
        reader.deserialize_any(MemberVisitor).map(Unique)
    }
}
