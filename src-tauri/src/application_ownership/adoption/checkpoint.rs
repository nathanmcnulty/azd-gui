//! The only allowed change is the producer's application insertion and
//! paired timestamps. Hash the projected JSON, independently of key order,
//! so recovery needs no copy of the checkpoint or its unrelated contents.
use super::*;
use serde::de::{Deserializer, Error, MapAccess, SeqAccess, Visitor};
use serde_json::value::RawValue;
use std::collections::{BTreeMap, HashSet};

type Object = BTreeMap<String, Node>;

#[derive(Serialize)]
enum Node {
    Object(Object),
    Array(Vec<Node>),
    Text(String),
    // JsonNode preserves unrelated numeric tokens. Never round through f64.
    Literal(String),
}

// PowerShell object keys use ordinal case-insensitive comparison. Apply
// single-scalar uppercase mappings without expansions (e.g. ß to SS) or
// the dotless-i and long-s mappings excluded by .NET ordinal comparison.
fn folded(key: &str) -> String {
    key.chars()
        .map(|c| {
            let mut upper = c.to_uppercase();
            let first = upper.next().unwrap_or(c);
            if matches!(c, 'ı' | 'ſ') || upper.next().is_some() {
                c
            } else {
                first
            }
        })
        .collect()
}

struct Container(usize);

impl<'de> Visitor<'de> for Container {
    type Value = Node;

    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("checkpoint container")
    }

    fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Node, M::Error> {
        let mut keys = HashSet::new();
        let mut values = Object::new();
        while let Some((key, raw)) = map.next_entry::<String, &'de RawValue>()? {
            if key.is_empty() || !keys.insert(folded(&key)) {
                return Err(M::Error::custom("ambiguous checkpoint key"));
            }
            let node =
                Node::read(raw, self.0).ok_or_else(|| M::Error::custom("invalid property"))?;
            values.insert(key, node);
        }
        Ok(Node::Object(values))
    }

    fn visit_seq<S: SeqAccess<'de>>(self, mut seq: S) -> Result<Node, S::Error> {
        let mut values = Vec::new();
        while let Some(raw) = seq.next_element::<&'de RawValue>()? {
            values.push(Node::read(raw, self.0).ok_or_else(|| S::Error::custom("invalid item"))?);
        }
        Ok(Node::Array(values))
    }
}

impl Node {
    fn read(raw: &RawValue, depth: usize) -> Option<Self> {
        let token = raw.get();
        match token.as_bytes().first()? {
            b'{' | b'[' if depth < 64 => serde_json::Deserializer::from_str(token)
                .deserialize_any(Container(depth + 1))
                .ok(),
            b'{' | b'[' => None,
            b'"' => Some(Self::Text(serde_json::from_str(token).ok()?)),
            _ => Some(Self::Literal(token.into())),
        }
    }

    fn parse(bytes: &[u8]) -> Option<Object> {
        match Self::read(serde_json::from_slice(bytes).ok()?, 0)? {
            Self::Object(map) => Some(map),
            _ => None,
        }
    }

    fn object(&mut self) -> Option<&mut Object> {
        match self {
            Node::Object(map) => Some(map),
            _ => None,
        }
    }
}

pub(super) fn unique(bytes: &[u8]) -> bool {
    Node::parse(bytes).is_some()
}

fn section<'a>(parent: &'a mut Object, key: &str) -> Option<&'a mut Object> {
    if parent
        .keys()
        .any(|k| k != key && k.eq_ignore_ascii_case(key))
    {
        return None;
    }
    parent
        .entry(key.into())
        .or_insert_with(|| Node::Object(Object::new()))
        .object()
}

fn fingerprint(state: Object) -> Option<String> {
    Some(hash(&serde_json::to_vec(&state).ok()?))
}

// Compute before approval. Only the trusted binding supplies the new IDs.
pub(super) fn projected(
    initial: &[u8],
    target: &Target,
    client: Uuid,
    host: &str,
) -> Option<String> {
    projection(initial, target, client, host, "explicitAdoption")
}

pub(super) fn legacy_projection(target: &Target, client: Uuid, host: &str) -> Option<String> {
    projection(&[], target, client, host, "legacyEnvironmentValidated")
}

fn projection(
    initial: &[u8],
    target: &Target,
    client: Uuid,
    host: &str,
    source: &str,
) -> Option<String> {
    let tenant = target.tenant_id.to_string();
    let mut state = if initial.is_empty() {
        Node::parse(&serde_json::to_vec(&json!({
            "schemaVersion":"1.1","tenantId":tenant,
            "contexts":{},"conditionalAccessPolicies":{},"appliedRoleRules":{},"pendingRoleRules":{}
        })).ok()?)?
    } else {
        Node::parse(initial)?
    };
    if !matches!(state.get("schemaVersion"), Some(Node::Text(s)) if s == "1.1")
        || !matches!(state.get("tenantId"), Some(Node::Text(s)) if *s == tenant)
        || [
            "contexts",
            "conditionalAccessPolicies",
            "appliedRoleRules",
            "pendingRoleRules",
        ]
        .iter()
        .any(|key| !matches!(state.get(*key), Some(Node::Object(_))))
    {
        return None;
    }
    state.retain(|k, _| !k.eq_ignore_ascii_case("updatedAt"));
    let session = section(
        section(&mut state, "optionalResources")?,
        "sessionRevocation",
    )?;
    if session
        .keys()
        .any(|k| k.eq_ignore_ascii_case("application"))
    {
        return None;
    }
    let application = Node::parse(
        &serde_json::to_vec(&json!({
            "objectId":target.object_id, "clientId":client,
            "identifierUri":format!("api://{host}/{client}"),
            "configurationState":"configured", "ownershipSource":source
        }))
        .ok()?,
    )?;
    session.insert("application".into(), Node::Object(application));
    fingerprint(state)
}

fn utc_timestamp(s: &str) -> bool {
    s.len() == 33
        && s.ends_with("+00:00")
        && !s.starts_with("0000")
        && s.as_bytes()[10] == b'T'
        && s.as_bytes()[19] == b'.'
        && s.get(17..19) != Some("60")
        && s.as_bytes()[20..27].iter().all(u8::is_ascii_digit)
        && crate::timestamp::Timestamp::parse(s).is_some()
}

pub(super) fn readback(bytes: &[u8]) -> Option<String> {
    let mut state = Node::parse(bytes)?;
    let Node::Text(updated) = state.remove("updatedAt")? else {
        return None;
    };
    let application = state
        .get_mut("optionalResources")?
        .object()?
        .get_mut("sessionRevocation")?
        .object()?
        .get_mut("application")?
        .object()?;
    let Node::Text(recorded) = application.remove("recordedAt")? else {
        return None;
    };
    if updated != recorded || !utc_timestamp(&updated) {
        return None;
    }
    fingerprint(state)
}

// A matching explicit record can be reviewed. The insertion path still
// refuses any existing application, including a matching record.
pub(super) fn compatible(bytes: &[u8], target: &Target, host: Option<&str>) -> Option<()> {
    check_application(bytes, target, host, None)
}

pub(super) fn has_application(bytes: &[u8], target: &Target, source: &str) -> bool {
    check_application(bytes, target, None, Some(source)).is_some()
}

fn check_application(
    bytes: &[u8],
    target: &Target,
    host: Option<&str>,
    required: Option<&str>,
) -> Option<()> {
    if bytes.is_empty() {
        return required.is_none().then_some(());
    }
    let mut state = Node::parse(bytes)?;
    let client = target.expected_application_id?;
    let tenant = target.tenant_id.to_string();
    if !matches!(state.get("tenantId"),Some(Node::Text(id)) if id==&tenant)
        || !matches!(state.get("schemaVersion"),Some(Node::Text(v)) if v=="1.1")
    {
        return None;
    }
    let session = section(
        section(&mut state, "optionalResources")?,
        "sessionRevocation",
    )?;
    if !session
        .keys()
        .any(|k| k.eq_ignore_ascii_case("application"))
    {
        return required.is_none().then_some(());
    }
    let record = session.get_mut("application")?.object()?;
    let text = |name: &str| match record.get(name)? {
        Node::Text(s) => Some(s.as_str()),
        _ => None,
    };
    let uri = text("identifierUri")?
        .strip_prefix("api://")?
        .strip_suffix(&format!("/{client}"))?;
    (text("objectId")? == target.object_id.to_string()
        && text("clientId")? == client.to_string()
        && text("ownershipSource")? == required.unwrap_or("explicitAdoption")
        && text("configurationState")? == "configured"
        && valid_endpoint_host(uri)
        && host.is_none_or(|value| value == uri))
    .then_some(())
}
