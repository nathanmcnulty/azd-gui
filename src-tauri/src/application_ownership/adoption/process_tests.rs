use super::*;
use std::cell::Cell;

// Attribute attempts by private fixture project so concurrent workers in
// other tests cannot hide a short-lived or immediately reaped child.
static SPAWN_ATTEMPTS: Mutex<Vec<String>> = Mutex::new(Vec::new());

pub(super) fn record_spawn_attempt(root: &str) {
    SPAWN_ATTEMPTS.lock().unwrap().push(root.to_owned());
}

pub(in crate::application_ownership::adoption) fn spawn_attempts(root: &str) -> usize {
    SPAWN_ATTEMPTS
        .lock()
        .unwrap()
        .iter()
        .filter(|path| path.as_str() == root)
        .count()
}

pub(in crate::application_ownership::adoption) fn provision(assets: [Vec<u8>; 4]) -> Provision {
    Provision::new(Some(runtime::fixture()), assets).unwrap()
}

fn worker() -> Worker {
    let path = PathBuf::from(std::env::var_os("AZD_GUI_TEST_ADOPTION_PIN_DIR").unwrap());
    provision(ASSETS.map(|(name, _, _)| fs::read(path.join(name)).unwrap()))
        .issue()
        .unwrap()
        .1
}

fn reaped(worker: &Worker) {
    let pid = worker.pid.load(Ordering::Acquire);
    assert!(pid > 0);
    assert!(!Path::new("/proc").join(pid.to_string()).exists());
}

pub(in crate::application_ownership::adoption) fn real(
    producer: &Producer,
    decision: &Decision,
    operation: Uuid,
    expect_refusal: bool,
    read: &mut dyn FnMut(&Decision) -> Option<Value>,
    recheck: &mut dyn FnMut(&Decision) -> bool,
) -> Option<Response> {
    let worker = worker();
    let calls = Cell::new(0);
    let locked = || {
        assert!(Project::acquire(&decision.project_root, &decision.environment).is_none());
        let root = fs::File::open(&decision.project_root).unwrap();
        assert!(matches!(
            root.try_lock(),
            Err(std::fs::TryLockError::WouldBlock)
        ));
    };
    let result = worker.apply(
        producer,
        decision,
        operation,
        &mut |d| {
            locked();
            assert_eq!(calls.replace(1), 0);
            read(d)
        },
        &mut |d| {
            locked();
            assert_eq!(calls.replace(2), 1);
            recheck(d)
        },
    );
    reaped(&worker);
    assert!(Project::acquire(&decision.project_root, &decision.environment).is_none());
    fs::File::open(&decision.project_root)
        .unwrap()
        .try_lock()
        .unwrap();
    // Distinguish an explicit producer result from transport failure mapped
    // to the same outcome before consumption.
    assert!(worker.clean_response.load(Ordering::Acquire));
    if expect_refusal {
        assert_eq!(calls.get(), 0);
        assert!(matches!(result, Some(Response::FailedBeforeCommit {})));
        eprintln!("pinned PIM returned failedBeforeCommit, clean exit, zero callbacks");
    } else {
        assert_eq!(calls.get(), 2);
        eprintln!(
            "exact pinned PIM: both native callbacks under both locks, reaped before GUI unlock"
        );
        assert!(matches!(result, Some(Response::OwnershipRecorded { .. })));
    }
    assert!(matches!(
        worker.apply(
            producer,
            decision,
            operation,
            &mut |_| panic!(),
            &mut |_| panic!()
        ),
        Some(Response::FailedBeforeCommit {})
    ));
    result
}

// This distinct peer exercises only the framing and lifetime contract. It
// cannot be selected by the normal worker or used as checkpoint evidence.
pub(super) const PEER: &str = r#"
$ErrorActionPreference = 'Stop'
$case = 'SCENARIO'
$init = [Console]::ReadLine().Split(' ',7)
$prefix = $init[0..3] -join ' '
if ($env:AZD_GUI_TEST_ADOPTION_PIN_DIR -or $env:AZURE_CONFIG_DIR -or $init[2] -ne "$PID") { exit 9 }
$decision = ConvertFrom-Json -AsHashtable -DateKind String -InputObject $init[6]
$pairs = [Collections.Generic.List[object]]::new()
foreach ($key in $decision.Keys) { $pairs.Add(@($key,$decision[$key])) }
$snapshot = ConvertTo-Json -Compress -Depth 4 -InputObject $pairs
$read = "$prefix 2 readEvidence $snapshot"
$check = "$prefix 4 recheck $snapshot"
function Send($line) { [Console]::WriteLine($line) }
switch ($case) {
    'before' { exit 3 }
    'early-timeout' { [Threading.Thread]::Sleep(30000) }
    'stale' { Send ("stale " + $read); exit }
    'order' { Send $check; exit }
    'oversize' { Send ('a' * 65536); exit }
}
Send $read
$evidence = [Console]::ReadLine()
if ($evidence -cne "$prefix 3 evidence {}") { exit 4 }
if ($case -eq 'duplicate') { Send $read; exit }
Send $check
$answer = [Console]::ReadLine()
if ($answer -ceq "$prefix 5 authority false") {
    Send ($prefix + ' 6 result {"outcome":"declined"}')
    exit 0
}
if ($answer -cne "$prefix 5 authority true") { exit 5 }
$terminal = $prefix + ' 6 result {"outcome":"failedBeforeCommit"}'
switch ($case) {
    'after' { exit 3 }
    'timeout' { [Threading.Thread]::Sleep(30000) }
    'replay' { Send $check; exit }
    'duplicate-result' { Send $terminal }
    'exit-error' { Send $terminal; exit 7 }
    'bad-result' { Send ($prefix + ' 6 result {'); exit }
}
Send $terminal
exit 0
"#;

#[test]
#[ignore = "requires private Linux scratch, reviewed raw assets and PowerShell 7.6"]
fn single_use_process_boundary() {
    let dir = PathBuf::from(std::env::var_os("AZD_GUI_TEST_ADOPTION_PIN_DIR").unwrap());
    let producer =
        Producer::pinned(ASSETS.map(|(name, _, _)| fs::read(dir.join(name)).unwrap())).unwrap();
    let root = tempfile::tempdir().unwrap();
    for name in [".azure", ".azure/dev"] {
        let path = root.path().join(name);
        fs::create_dir(&path).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let decision = Decision {
        project_root: root.path().to_str().unwrap().into(),
        environment: "dev".into(),
        tenant_id: Uuid::new_v4(),
        subscription_id: Uuid::new_v4(),
        operator_account: "operator@example.test".into(),
        workflow_resource_id: "fixture".into(),
        workflow_principal_id: Uuid::new_v4(),
        hostname: "example.test".into(),
        object_id: Uuid::new_v4(),
        client_id: Uuid::new_v4(),
        expected_state_sha256: "absent".into(),
        expires_at: "2030-01-01T00:00:00Z".into(),
        approved: true,
    };
    let lock = Project::acquire(&decision.project_root, "dev").unwrap();
    let invalid = worker();
    let mut drifted = Producer(producer.0.clone());
    drifted.0[0][0] ^= 1;
    assert!(matches!(
        invalid.apply(
            &drifted,
            &decision,
            Uuid::new_v4(),
            &mut |_| panic!(),
            &mut |_| panic!()
        ),
        Some(Response::FailedBeforeCommit {})
    ));
    assert_eq!(invalid.pid.load(Ordering::Acquire), 0);
    for (case, count, expected) in [
        ("before", 0, "failed"),
        ("stale", 0, "failed"),
        ("order", 0, "failed"),
        ("oversize", 0, "failed"),
        ("duplicate", 1, "failed"),
        ("refuse", 2, "declined"),
        ("explicit", 2, "failed"),
        ("after", 2, "uncertain"),
        ("replay", 2, "uncertain"),
        ("duplicate-result", 2, "uncertain"),
        ("exit-error", 2, "uncertain"),
        ("bad-result", 2, "uncertain"),
        ("early-timeout", 0, "failed"),
        ("timeout", 2, "uncertain"),
    ] {
        let mut instance = worker();
        instance.fixture = Some(case);
        if case.ends_with("timeout") {
            instance.budget = Duration::from_secs(7);
        }
        let calls = Cell::new(0);
        let started = Instant::now();
        let result = instance.apply(
            &producer,
            &decision,
            Uuid::new_v4(),
            &mut |_| {
                assert_eq!(calls.replace(1), 0);
                Some(json!({}))
            },
            &mut |_| {
                assert_eq!(calls.replace(2), 1);
                case != "refuse"
            },
        );
        reaped(&instance);
        if case.ends_with("timeout") {
            assert!(
                started.elapsed() >= instance.budget && started.elapsed() < Duration::from_secs(20)
            );
        }
        assert!(Project::acquire(&decision.project_root, "dev").is_none());
        assert_eq!(
            lock.snapshot(&decision.project_root, "dev").unwrap(),
            Vec::<u8>::new()
        );
        assert_eq!(calls.get(), count, "{case}");
        let actual = match result {
            Some(Response::FailedBeforeCommit {}) => "failed",
            Some(Response::Declined {}) => "declined",
            Some(Response::CommitUncertain {}) => "uncertain",
            _ => panic!("unexpected result for {case}"),
        };
        assert_eq!(actual, expected, "{case}");
        eprintln!("offline peer {case}: {actual}, {count} callbacks, reaped under exclusion");
    }
}
