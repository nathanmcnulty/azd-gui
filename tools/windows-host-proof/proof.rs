#![cfg(test)]
#![cfg_attr(not(windows), allow(dead_code))]
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use uuid::Uuid;

include!(concat!(env!("OUT_DIR"), "/contract.rs"));
#[path = "../../src-tauri/src/application_ownership/adoption/checkpoint.rs"]
mod checkpoint;
#[path = "../../src-tauri/src/application_ownership/adoption/protocol.rs"]
mod protocol;
#[allow(dead_code)]
#[path = "../../src-tauri/src/timestamp.rs"]
mod timestamp;

#[cfg(all(windows, target_arch = "x86_64"))]
mod native;

struct Target {
    tenant_id: Uuid,
    object_id: Uuid,
    expected_application_id: Option<Uuid>,
}

const HOST: &str = "example.logic.azure.com";
fn valid_endpoint_host(host: &str) -> bool {
    host == HOST
}

fn decision(project_root: String, prior: &[u8]) -> Decision {
    let expiry = time::OffsetDateTime::now_utc() + time::Duration::minutes(2);
    Decision {
        project_root,
        environment: "dev".into(),
        tenant_id: "11111111-1111-4111-8111-111111111111".parse().unwrap(),
        subscription_id: "22222222-2222-4222-8222-222222222222".parse().unwrap(),
        operator_account: "operator@example.invalid".into(),
        workflow_resource_id: "/subscriptions/22222222-2222-4222-8222-222222222222/resourcegroups/rg/providers/microsoft.logic/workflows/pim-example".into(),
        workflow_principal_id: "33333333-3333-4333-8333-333333333333".parse().unwrap(),
        hostname: HOST.into(),
        object_id: "44444444-4444-4444-8444-444444444444".parse().unwrap(),
        client_id: "55555555-5555-4555-8555-555555555555".parse().unwrap(),
        expected_state_sha256: state_hash(prior),
        expires_at: expiry.replace_nanosecond(0).unwrap().format(&time::format_description::well_known::Rfc3339).unwrap(),
        approved: true,
    }
}

fn target(d: &Decision) -> Target {
    Target {
        tenant_id: d.tenant_id,
        object_id: d.object_id,
        expected_application_id: Some(d.client_id),
    }
}

fn evidence(d: &Decision) -> Value {
    json!({
        "tenantId":d.tenant_id,"subscriptionId":d.subscription_id,
        "operatorAccount":d.operator_account,"hostname":d.hostname,
        "workflow":{"id":d.workflow_resource_id,"identity":{"principalId":d.workflow_principal_id}},
        "application":{"id":d.object_id,"appId":d.client_id,"signInAudience":"AzureADMyOrg",
            "identifierUris":[format!("api://{HOST}/{}",d.client_id)],
            "api":{"requestedAccessTokenVersion":2}}
    })
}

// Legacy inspection has no path to the worker or to receipt acceptance.
#[derive(Clone, Copy)]
enum Read {
    Adoption,
    LegacyInspection,
}
impl Read {
    fn permitted(self, len: u64) -> bool {
        (1..=match self {
            Self::Adoption => MAX_STATE,
            Self::LegacyInspection => MAX_RECOVERY_STATE,
        })
            .contains(&len)
    }
}

#[test]
fn distinct_limits() {
    assert!(!Read::Adoption.permitted(0));
    assert!(Read::Adoption.permitted(1_048_576));
    assert!(!Read::Adoption.permitted(1_048_577));
    assert!(Read::LegacyInspection.permitted(6_295_552));
    assert!(!Read::LegacyInspection.permitted(6_295_553));
}

#[test]
fn receipt_requires_full_projection_and_byte_match() {
    let d = decision("fixture".into(), &[]);
    let projected = checkpoint::projected(&[], &target(&d), d.client_id, HOST).unwrap();
    let stamp = "2026-01-01T00:00:00.0000000+00:00";
    let mut state = json!({
        "schemaVersion":"1.1","tenantId":d.tenant_id,"updatedAt":stamp,
        "contexts":{},"conditionalAccessPolicies":{},"appliedRoleRules":{},"pendingRoleRules":{},
        "optionalResources":{"sessionRevocation":{"application":{
            "objectId":d.object_id,"clientId":d.client_id,"recordedAt":stamp,
            "identifierUri":format!("api://{HOST}/{}",d.client_id),
            "ownershipSource":"explicitAdoption","configurationState":"configured"}}}
    });
    let bytes = serde_json::to_vec(&state).unwrap();
    let mut receipt = Recorded {
        application_object_id: d.object_id.to_string(),
        application_client_id: d.client_id.to_string(),
        ownership_source: "explicitAdoption".into(),
        state_sha256: hash(&bytes),
    };
    assert!(receipt.matches(&d, &bytes, &projected));
    state["contexts"]["unexpected"] = json!(true);
    let changed = serde_json::to_vec(&state).unwrap();
    receipt.state_sha256 = hash(&changed);
    assert!(!receipt.matches(&d, &bytes, &projected));
    assert!(!receipt.matches(&d, &changed, &projected));
}
