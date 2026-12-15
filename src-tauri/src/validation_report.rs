use crate::evidence::{
    correlate, parse_evidence, EvidenceBindingState, EvidenceNextAction, EvidenceParseError,
    ExpectedEvidenceContext,
};
use crate::timestamp::Timestamp;
use once_cell::sync::Lazy;
use regex::Regex;
use serde::{Deserialize, Serialize, Serializer};
use serde_json::{Map, Value};
use std::{fs, io::Read, path::Path};

const REPORT_DIRECTORY: &str = "reports";
const REPORT_FILE: &str = "deployment-validation.json";
const MAX_REPORT_BYTES: u64 = 1024 * 1024;
const MAX_CHECKS: usize = 500;
const MAX_CHECK_ID_LENGTH: usize = 96;

const MAX_SAFE_JS_INTEGER: u64 = (1 << 53) - 1;

fn serialize_duration_ms<S: Serializer>(
    duration_ms: &u64,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    if *duration_ms <= MAX_SAFE_JS_INTEGER {
        serializer.serialize_u64(*duration_ms)
    } else {
        serializer.collect_str(duration_ms)
    }
}

static CHECK_ID: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"^[a-z][a-z0-9.-]+$").expect("valid check identifier pattern"));

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ValidationReportState {
    Available,
    NotFound,
    Invalid,
    UnsafePath,
    TooLarge,
    FutureVersion,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ValidationReportRead {
    pub state: ValidationReportState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub report: Option<ValidationReport>,
}

impl ValidationReportRead {
    fn unavailable(state: ValidationReportState) -> Self {
        Self {
            state,
            report: None,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ValidationReport {
    pub started_at: String,
    pub completed_at: String,
    #[serde(serialize_with = "serialize_duration_ms")]
    pub duration_ms: u64,
    pub mode: ValidationMode,
    pub outcome: ValidationOutcome,
    pub summary: ValidationSummary,
    pub environment_binding: EnvironmentBinding,
    pub checks: Vec<ValidationCheck>,
    pub binding_state: EvidenceBindingState,
    pub next_actions: Vec<EvidenceNextAction>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ValidationMode {
    Plan,
    Verify,
    Delivery,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ValidationOutcome {
    Planned,
    Passed,
    PassedWithWarnings,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ValidationPhase {
    Context,
    Infrastructure,
    Identity,
    Configuration,
    Security,
    Runtime,
    Delivery,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ValidationStatus {
    Pass,
    Fail,
    Warning,
    Info,
    Skipped,
    Planned,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ValidationSideEffect {
    None,
    ReadOnly,
    NegativeProbe,
    SyntheticDelivery,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum EnvironmentBinding {
    #[serde(rename = "environmentMatch")]
    Match,
    #[serde(rename = "environmentMismatch")]
    Mismatch,
    #[serde(rename = "environmentUnbound")]
    Unbound,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ValidationSummary {
    pub pass: u32,
    pub fail: u32,
    pub warning: u32,
    pub info: u32,
    pub skipped: u32,
    pub planned: u32,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ValidationCheck {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub phase: ValidationPhase,
    pub status: ValidationStatus,
    pub side_effect: ValidationSideEffect,
    #[serde(serialize_with = "serialize_duration_ms")]
    pub duration_ms: u64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RawValidationReport {
    schema_version: String,
    report_type: String,
    started_at: String,
    completed_at: String,
    duration_ms: u64,
    template: RawTemplate,
    environment: Option<RawEnvironment>,
    mode: ValidationMode,
    requirements: RawRequirements,
    outcome: ValidationOutcome,
    summary: ValidationSummary,
    checks: Vec<RawValidationCheck>,
    next_steps: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RawTemplate {
    name: String,
    version: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RawEnvironment {
    name: Option<String>,
    tenant_id: Option<String>,
    subscription_id: Option<String>,
    resource_group: Option<String>,
    azure_cloud: Option<String>,
    graph_environment: Option<String>,
    metadata: Option<Map<String, Value>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RawRequirements {
    tools: Vec<String>,
    modules: Vec<String>,
    permissions: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RawValidationCheck {
    id: String,
    phase: ValidationPhase,
    title: String,
    status: ValidationStatus,
    summary: String,
    evidence: Map<String, Value>,
    remediation: Option<String>,
    expected: Option<Value>,
    actual: Option<Value>,
    metadata: Option<Map<String, Value>>,
    duration_ms: u64,
    side_effect: ValidationSideEffect,
}

#[cfg(test)]
pub fn read(project_root: &Path, selected_environment: Option<&str>) -> ValidationReportRead {
    read_with_context(project_root, selected_environment, None)
}

pub fn read_with_context(
    project_root: &Path,
    selected_environment: Option<&str>,
    expected: Option<&ExpectedEvidenceContext>,
) -> ValidationReportRead {
    match read_inner(project_root, selected_environment, expected) {
        Ok(report) => ValidationReportRead {
            state: ValidationReportState::Available,
            report: Some(report),
        },
        Err(state) => ValidationReportRead::unavailable(state),
    }
}

fn read_inner(
    project_root: &Path,
    selected_environment: Option<&str>,
    expected: Option<&ExpectedEvidenceContext>,
) -> Result<ValidationReport, ValidationReportState> {
    let bytes = read_fixed_report_bytes(project_root, REPORT_FILE, MAX_REPORT_BYTES)?;
    let value: Value =
        serde_json::from_slice(&bytes).map_err(|_| ValidationReportState::Invalid)?;
    let schema = value
        .get("schemaVersion")
        .and_then(Value::as_str)
        .ok_or(ValidationReportState::Invalid)?;
    if schema != "1.0" && schema != "1.1" {
        return Err(
            if schema
                .split_once('.')
                .and_then(|(major, minor)| {
                    Some((major.parse::<u32>().ok()?, minor.parse::<u32>().ok()?))
                })
                .is_some_and(|(major, minor)| major > 1 || major == 1 && minor > 1)
            {
                ValidationReportState::FutureVersion
            } else {
                ValidationReportState::Invalid
            },
        );
    }
    let raw: RawValidationReport =
        serde_json::from_value(value).map_err(|_| ValidationReportState::Invalid)?;
    project_report(raw, selected_environment, expected)
}

pub(crate) fn read_fixed_report_bytes(
    project_root: &Path,
    report_file: &str,
    max_bytes: u64,
) -> Result<Vec<u8>, ValidationReportState> {
    if report_file.is_empty()
        || report_file == "."
        || report_file == ".."
        || report_file.contains('/')
        || report_file.contains('\\')
    {
        return Err(ValidationReportState::Invalid);
    }
    if is_link_or_reparse(project_root).map_err(|_| ValidationReportState::Invalid)? {
        return Err(ValidationReportState::UnsafePath);
    }
    let root = fs::canonicalize(project_root).map_err(|_| ValidationReportState::Invalid)?;
    if !root.is_dir() {
        return Err(ValidationReportState::Invalid);
    }

    let reports = root.join(REPORT_DIRECTORY);
    let report_path = reports.join(report_file);
    let report_metadata = safe_report_metadata(&reports, &report_path)?;
    if report_metadata.len() > max_bytes {
        return Err(ValidationReportState::TooLarge);
    }

    let mut bytes = Vec::new();
    fs::File::open(&report_path)
        .map_err(|_| ValidationReportState::Invalid)?
        .take(max_bytes + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| ValidationReportState::Invalid)?;
    if bytes.len() as u64 > max_bytes {
        return Err(ValidationReportState::TooLarge);
    }

    // Recheck after reading so a replacement cannot turn this fixed child path into a link.
    let _ = safe_report_metadata(&reports, &report_path)?;
    let canonical_report =
        fs::canonicalize(&report_path).map_err(|_| ValidationReportState::Invalid)?;
    if !canonical_report.starts_with(&root) {
        return Err(ValidationReportState::UnsafePath);
    }
    Ok(bytes)
}

fn safe_report_metadata(
    reports: &Path,
    report_path: &Path,
) -> Result<fs::Metadata, ValidationReportState> {
    match fs::symlink_metadata(reports) {
        Ok(metadata) => {
            if is_link_or_reparse(reports).map_err(|_| ValidationReportState::Invalid)? {
                return Err(ValidationReportState::UnsafePath);
            }
            if !metadata.is_dir() {
                return Err(ValidationReportState::Invalid);
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(ValidationReportState::NotFound);
        }
        Err(_) => return Err(ValidationReportState::Invalid),
    }

    let metadata = match fs::symlink_metadata(report_path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(ValidationReportState::NotFound);
        }
        Err(_) => return Err(ValidationReportState::Invalid),
    };
    if is_link_or_reparse(report_path).map_err(|_| ValidationReportState::Invalid)? {
        return Err(ValidationReportState::UnsafePath);
    }
    if !metadata.is_file() {
        return Err(ValidationReportState::Invalid);
    }
    Ok(metadata)
}

fn is_link_or_reparse(path: &Path) -> std::io::Result<bool> {
    let metadata = fs::symlink_metadata(path)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        Ok(metadata.file_type().is_symlink() || metadata.file_attributes() & 0x400 != 0)
    }
    #[cfg(not(windows))]
    {
        Ok(metadata.file_type().is_symlink())
    }
}

fn project_report(
    raw: RawValidationReport,
    selected_environment: Option<&str>,
    expected: Option<&ExpectedEvidenceContext>,
) -> Result<ValidationReport, ValidationReportState> {
    if !matches!(raw.schema_version.as_str(), "1.0" | "1.1")
        || raw.report_type != "azdDeploymentValidation"
        || raw.template.name.is_empty()
        || raw.template.version.is_empty()
        || raw.checks.len() > MAX_CHECKS
    {
        return Err(ValidationReportState::Invalid);
    }
    let started_at = Timestamp::parse(&raw.started_at)
        .ok_or(ValidationReportState::Invalid)?
        .format();
    let completed_at = Timestamp::parse(&raw.completed_at)
        .ok_or(ValidationReportState::Invalid)?
        .format();

    let mut summary = ValidationSummary::default();
    let checks = raw
        .checks
        .into_iter()
        .map(|check| {
            if check.id.len() > MAX_CHECK_ID_LENGTH
                || !CHECK_ID.is_match(&check.id)
                || check.title.is_empty()
                || check.summary.is_empty()
            {
                return None;
            }
            let _ = (
                check.evidence,
                check.remediation,
                check.expected,
                check.actual,
                check.metadata,
            );
            match check.status {
                ValidationStatus::Pass => summary.pass += 1,
                ValidationStatus::Fail => summary.fail += 1,
                ValidationStatus::Warning => summary.warning += 1,
                ValidationStatus::Info => summary.info += 1,
                ValidationStatus::Skipped => summary.skipped += 1,
                ValidationStatus::Planned => summary.planned += 1,
            }
            Some(ValidationCheck {
                id: matches!(
                    check.id.as_str(),
                    "context.template-root"
                        | "context.azure-cli-session"
                        | "infrastructure.resource-group"
                )
                .then_some(check.id),
                phase: check.phase,
                status: check.status,
                side_effect: check.side_effect,
                duration_ms: check.duration_ms,
            })
        })
        .collect::<Option<Vec<_>>>()
        .ok_or(ValidationReportState::Invalid)?;

    // Match the reference producer's precedence; never display contradictory totals or success.
    let outcome = if summary.fail > 0 {
        ValidationOutcome::Failed
    } else if matches!(raw.mode, ValidationMode::Plan) {
        ValidationOutcome::Planned
    } else if summary.warning > 0 {
        ValidationOutcome::PassedWithWarnings
    } else {
        ValidationOutcome::Passed
    };
    if summary != raw.summary || outcome != raw.outcome {
        return Err(ValidationReportState::Invalid);
    }

    // Parsing these fields validates the envelope but deliberately does not disclose them.
    let _ = (
        raw.requirements.tools,
        raw.requirements.modules,
        raw.requirements.permissions,
        raw.next_steps,
    );
    let environment_binding = match (
        selected_environment.filter(|value| !value.is_empty()),
        raw.environment.as_ref().and_then(|environment| {
            environment
                .name
                .as_deref()
                .filter(|value| !value.is_empty())
        }),
    ) {
        (Some(selected), Some(report_environment)) if selected == report_environment => {
            EnvironmentBinding::Match
        }
        (Some(_), Some(_)) => EnvironmentBinding::Mismatch,
        _ => EnvironmentBinding::Unbound,
    };
    if let Some(environment) = raw.environment.as_ref() {
        let _ = (
            &environment.tenant_id,
            &environment.subscription_id,
            &environment.resource_group,
            &environment.azure_cloud,
            &environment.graph_environment,
        );
    }

    let evidence_value = raw
        .environment
        .as_ref()
        .and_then(|environment| environment.metadata.as_ref())
        .and_then(|metadata| metadata.get("azdManagementEvidence"));
    let (binding_state, next_actions) = if raw.schema_version == "1.0" {
        if evidence_value.is_some() {
            return Err(ValidationReportState::Invalid);
        }
        (EvidenceBindingState::LegacyUnbound, Vec::new())
    } else {
        let value = evidence_value.ok_or(ValidationReportState::Invalid)?;
        let (classes, operations): (&[&str], &[&str]) =
            if matches!(raw.mode, ValidationMode::Delivery) {
                (&["delivery"], &["delivery"])
            } else {
                (&["validation"], &["validate"])
            };
        let evidence = parse_evidence(value, classes, operations).map_err(|error| match error {
            EvidenceParseError::Invalid => ValidationReportState::Invalid,
            EvidenceParseError::FutureVersion => ValidationReportState::FutureVersion,
        })?;
        let binding_state = correlate(&evidence, expected);
        (binding_state, evidence.next_actions)
    };
    Ok(ValidationReport {
        started_at,
        completed_at,
        duration_ms: raw.duration_ms,
        mode: raw.mode,
        outcome,
        summary,
        environment_binding,
        checks,
        binding_state,
        next_actions,
    })
}

#[cfg(test)]
mod tests {
    use super::{read, read_with_context, ValidationReportState, MAX_REPORT_BYTES};
    use crate::evidence::{
        ExpectedEvidenceContext, OperationEvidenceContext, PersistedEvidenceOperation,
    };
    use serde_json::json;
    use std::fs;
    use tempfile::tempdir;

    fn report(environment: &str) -> serde_json::Value {
        json!({
            "schemaVersion": "1.0",
            "reportType": "azdDeploymentValidation",
            "startedAt": "2026-09-12T12:00:00Z",
            "completedAt": "2026-09-12T12:00:01Z",
            "durationMs": 1000,
            "template": { "name": "sample", "version": "0.1.0" },
            "environment": { "name": environment, "tenantId": "tenant-secret" },
            "mode": "verify",
            "requirements": { "tools": ["az"], "modules": [], "permissions": [] },
            "outcome": "passed",
            "summary": { "pass": 1, "fail": 0, "warning": 0, "info": 0, "skipped": 0, "planned": 0 },
            "checks": [{
                "id": "token.secret-value",
                "phase": "infrastructure",
                "title": "Bearer secret-value",
                "status": "pass",
                "summary": "CLIENT_SECRET=secret-value",
                "evidence": { "token": "secret-value" },
                "expected": "secret-value",
                "actual": "secret-value",
                "metadata": { "connectionString": "secret-value" },
                "durationMs": 5,
                "sideEffect": "readOnly"
            }],
            "nextSteps": ["https://example.invalid/?sig=secret-value"]
        })
    }

    fn write_report(root: &std::path::Path, value: serde_json::Value) {
        let reports = root.join("reports");
        fs::create_dir_all(&reports).unwrap();
        fs::write(
            reports.join("deployment-validation.json"),
            serde_json::to_vec(&value).unwrap(),
        )
        .unwrap();
    }

    fn expected() -> ExpectedEvidenceContext {
        let context = OperationEvidenceContext {
            project_id: "project-example".into(),
            environment: "dev".into(),
            azure_cloud: Some("AzureCloud".into()),
            tenant_id: Some("00000000-0000-0000-0000-000000000000".into()),
            subscription_id: Some("11111111-1111-1111-1111-111111111111".into()),
            resource_group: Some("rg-example-dev".into()),
            template_id: "example".into(),
            revision: Some("0123456789abcdef0123456789abcdef01234567".into()),
            contract_digest: Some("a".repeat(64)),
        };
        ExpectedEvidenceContext {
            current: context.clone(),
            operations: vec![PersistedEvidenceOperation {
                id: "22222222-2222-2222-2222-222222222222".into(),
                kind: "validate".into(),
                timestamp: "2026-09-21T04:53:46Z".into(),
                context: Some(context),
            }],
        }
    }

    #[test]
    fn round_trips_the_pinned_bound_producer_fixture() {
        let root = tempdir().unwrap();
        let value = serde_json::from_str(include_str!(
            "../tests/fixtures/deployment-validation-bound-v1.1.json"
        ))
        .unwrap();
        write_report(root.path(), value);
        let result = read_with_context(root.path(), Some("dev"), Some(&expected()));
        assert_eq!(result.state, ValidationReportState::Available);
        let report = result.report.unwrap();
        assert_eq!(
            report.binding_state,
            crate::evidence::EvidenceBindingState::Current
        );
        assert_eq!(report.next_actions.len(), 1);
        let serialized = serde_json::to_string(&report).unwrap();
        assert!(!serialized.contains("11111111-1111"));
        assert!(!serialized.contains("rg-example-dev"));
    }

    #[test]
    fn distinguishes_future_outer_contracts() {
        let root = tempdir().unwrap();
        let mut value: serde_json::Value = serde_json::from_str(include_str!(
            "../tests/fixtures/deployment-validation-bound-v1.1.json"
        ))
        .unwrap();
        value["schemaVersion"] = json!("1.2");
        write_report(root.path(), value);
        assert_eq!(
            read(root.path(), Some("dev")).state,
            ValidationReportState::FutureVersion
        );
    }

    #[test]
    fn projects_only_safe_contract_fields() {
        let root = tempdir().unwrap();
        write_report(root.path(), report("dev"));

        let result = read(root.path(), Some("dev"));
        assert!(matches!(result.state, ValidationReportState::Available));
        let serialized = serde_json::to_string(&result).unwrap();
        assert!(serialized.contains("infrastructure"));
        assert!(!serialized.contains("secret-value"));
        assert!(!serialized.contains("tenant-secret"));
        assert_eq!(
            result.report.unwrap().environment_binding,
            super::EnvironmentBinding::Match
        );
    }

    #[test]
    fn preserves_large_durations_in_the_renderer_response() {
        let root = tempdir().unwrap();
        for (duration, expected) in [
            (0, json!(0)),
            (4_320_000_030_u64, json!(4_320_000_030_u64)),
            (9_007_199_254_740_991, json!(9_007_199_254_740_991_u64)),
            (9_007_199_254_740_993, json!("9007199254740993")),
            (i64::MAX as u64, json!("9223372036854775807")),
        ] {
            let mut value = report("dev");
            value["durationMs"] = json!(duration);
            value["checks"][0]["durationMs"] = json!(duration);
            write_report(root.path(), value);

            let result = read(root.path(), Some("dev"));
            assert_eq!(result.state, ValidationReportState::Available, "{duration}");
            let response = serde_json::to_value(result).unwrap();
            assert_eq!(response["report"]["durationMs"], expected);
            assert_eq!(response["report"]["checks"][0]["durationMs"], expected);
        }
    }

    #[test]
    fn rejects_contradictory_totals_and_outcomes() {
        let root = tempdir().unwrap();
        let mut value = report("dev");
        value["checks"][0]["status"] = json!("fail");
        write_report(root.path(), value.clone());
        assert_eq!(
            read(root.path(), None).state,
            ValidationReportState::Invalid
        );
        value["summary"]["pass"] = json!(0);
        value["summary"]["fail"] = json!(1);
        write_report(root.path(), value.clone());
        assert_eq!(
            read(root.path(), None).state,
            ValidationReportState::Invalid
        );
        value["outcome"] = json!("failed");
        write_report(root.path(), value);
        assert_eq!(
            read(root.path(), None).state,
            ValidationReportState::Available
        );
    }

    #[test]
    fn distinguishes_missing_invalid_and_oversized_reports() {
        let root = tempdir().unwrap();
        assert!(matches!(
            read(root.path(), Some("dev")).state,
            ValidationReportState::NotFound
        ));

        write_report(root.path(), json!({ "schemaVersion": "0.9" }));
        assert!(matches!(
            read(root.path(), Some("dev")).state,
            ValidationReportState::Invalid
        ));

        fs::write(
            root.path().join("reports/deployment-validation.json"),
            vec![b'x'; MAX_REPORT_BYTES as usize + 1],
        )
        .unwrap();
        assert!(matches!(
            read(root.path(), Some("dev")).state,
            ValidationReportState::TooLarge
        ));
    }

    #[test]
    fn reports_environment_mismatches_without_disclosing_names() {
        let root = tempdir().unwrap();
        write_report(root.path(), report("other"));

        let result = read(root.path(), Some("dev"));
        assert!(matches!(result.state, ValidationReportState::Available));
        let serialized = serde_json::to_string(&result).unwrap();
        assert!(serialized.contains("environmentMismatch"));
        assert!(!serialized.contains("other"));
    }

    #[test]
    fn projects_the_reference_plan_fixture_without_exposing_report_text() {
        let root = tempdir().unwrap();
        let reports = root.path().join("reports");
        fs::create_dir_all(&reports).unwrap();
        fs::write(
            reports.join("deployment-validation.json"),
            include_bytes!("../tests/fixtures/reference-plan.json"),
        )
        .unwrap();

        let result = read(root.path(), Some("gui-plan-fixture"));
        assert!(matches!(result.state, ValidationReportState::Available));
        let report = result.report.unwrap();
        assert!(matches!(report.mode, super::ValidationMode::Plan));
        assert!(matches!(report.outcome, super::ValidationOutcome::Planned));
        assert_eq!(report.summary.planned, 3);
        assert_eq!(report.summary.skipped, 1);
        assert_eq!(report.checks.len(), 4);
        assert_eq!(report.environment_binding, super::EnvironmentBinding::Match);
        assert!(!serde_json::to_string(&report)
            .unwrap()
            .contains("gui-plan-fixture"));
    }

    #[cfg(unix)]
    #[test]
    fn rejects_a_symlinked_report_directory() {
        use std::os::unix::fs::symlink;

        let root = tempdir().unwrap();
        let target = tempdir().unwrap();
        fs::write(target.path().join("deployment-validation.json"), b"{}").unwrap();
        symlink(target.path(), root.path().join("reports")).unwrap();

        assert!(matches!(
            read(root.path(), Some("dev")).state,
            ValidationReportState::UnsafePath
        ));
    }
}
