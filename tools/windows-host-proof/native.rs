use super::*;
use protocol::Request;
use std::{
    env,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc,
    time::Duration,
};
#[path = "handles.rs"]
mod handles;
#[path = "pins.rs"]
mod pins;
use handles::{busy, Project};

// A distinct process must see sharing violations, not access denied,
// missing paths, or a generic failure. No fixture worker is launched here.
#[test]
#[ignore]
fn contender() {
    let root = PathBuf::from(env::var_os("PROOF_CONTENDER").unwrap());
    assert!(busy(&root.join(".azure")));
    assert!(busy(&root));
    println!("BOTH_BUSY");
}

fn contended(root: &Path) -> bool {
    let result = Command::new(env::current_exe().unwrap())
        .args(["--ignored", "--exact", "native::contender", "--nocapture"])
        .env_clear()
        .env("SystemRoot", env::var_os("SystemRoot").unwrap())
        .env("PROOF_CONTENDER", root)
        .output()
        .unwrap();
    result.status.success()
        && String::from_utf8_lossy(&result.stdout)
            .lines()
            .any(|s| s.ends_with("BOTH_BUSY"))
}

async fn exchange(
    pwsh: &Path,
    base: &Path,
    d: &Decision,
    owner: mpsc::Sender<Request>,
) -> Option<Response> {
    let mut child = tokio::process::Command::new(pwsh)
        .env_clear()
        .current_dir(base)
        .env("SystemRoot", env::var_os("SystemRoot").unwrap())
        .env("TEMP", base)
        .env("TMP", base)
        .env("TMPDIR", base)
        .env("USERPROFILE", base)
        .env("HOME", base)
        .env("POWERSHELL_TELEMETRY_OPTOUT", "1")
        .env("POWERSHELL_UPDATECHECK", "Off")
        .env("DOTNET_EnableDiagnostics", "0")
        .env("PSModulePath", "")
        .env("PATH", "")
        .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-File"])
        .arg(base.join("start.ps1"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();

    let run = async {
        let response = protocol::exchange(
            child.stdin.take().unwrap(),
            child.stdout.take().unwrap(),
            child.id().unwrap(),
            Uuid::new_v4(),
            d,
            owner,
        )
        .await;
        let status = child.wait().await.unwrap();
        (status, response)
    };
    match tokio::time::timeout(Duration::from_secs(45), run).await {
        Ok((status, response)) => {
            if response.is_some() {
                assert!(status.success());
            }
            response
        }
        Err(_) => {
            let _ = child.start_kill();
            child.wait().await.unwrap();
            panic!("Worker timed out. No replay.");
        }
    }
}

fn run_case(base: &Path, pwsh: &Path, sid: &str, case: &str) {
    let root = base.join(case);
    let project = Project::acquire(&root, sid);
    let before = {
        let _root = project.locked();
        assert!(contended(&root));
        project.snapshot(Read::Adoption).unwrap()
    };
    assert_eq!(
        before.1.len(),
        if case == "create" {
            0
        } else {
            MAX_STATE as usize
        }
    );
    let d = decision(root.to_str().unwrap().into(), &before.1);
    let projected = checkpoint::projected(&before.1, &target(&d), d.client_id, HOST).unwrap();
    assert!(busy(&root.join(".azure")));
    assert!(!busy(&root));

    let (send, recv) = mpsc::channel();
    let response = std::thread::scope(|scope| {
        let worker = scope.spawn(|| {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(exchange(pwsh, base, &d, send))
        });
        let callback = || {
            let request = recv.recv_timeout(Duration::from_secs(50)).unwrap();
            assert!(contended(&root));
            assert_eq!(project.snapshot(Read::Adoption).as_ref(), Some(&before));
            request
        };
        let Request::Read(reply) = callback() else {
            panic!("Expected evidence");
        };
        reply.send(evidence(&d)).unwrap();
        let Request::Recheck(reply) = callback() else {
            panic!("Expected recheck");
        };
        if case == "abort" {
            drop(reply);
        } else {
            reply.send(case != "decline").unwrap();
        }
        let response = worker.join().unwrap();
        assert!(recv.try_recv().is_err());
        response
    });

    // The worker has exited. Reacquire the producer lock before inspecting
    // any outcome, including lost authority. Never retry the worker.
    let inner = project.locked();
    assert!(contended(&root));
    let after = project.snapshot(Read::Adoption).unwrap();
    match (case, response) {
        ("abort", None) | ("decline", Some(Response::Declined {})) => assert_eq!(before, after),
        ("create" | "replace", Some(Response::OwnershipRecorded { receipt })) => {
            assert_ne!(before.0, after.0);
            assert!(receipt.matches(&d, &after.1, &projected));
            checkpoint::compatible(&after.1, &target(&d), Some(HOST)).unwrap();
            assert!(checkpoint::projected(&after.1, &target(&d), d.client_id, HOST).is_none());
        }
        _ => panic!("Unexpected or uncertain outcome. No replay."),
    }
    assert_eq!(
        std::fs::read_dir(root.join(".azure/dev")).unwrap().count(),
        1
    );
    drop(inner);
    drop(project);
    let released = Project::acquire(&root, sid);
    let _root = released.locked();
    assert_eq!(released.snapshot(Read::Adoption), Some(after));
    println!("{case} passed");
}

#[test]
#[ignore = "requires an independently reviewed disposable NTFS runner"]
fn offline_windows_host() {
    let pwsh = PathBuf::from(env::var_os("PROOF_PWSH").unwrap());
    assert!(pwsh.is_absolute());
    let id = Uuid::new_v4().simple().to_string();
    let base = PathBuf::from(env::var_os("TMP").unwrap()).join(&id);
    let pim = PathBuf::from(env::var_os("PROOF_PIM").unwrap());
    let result = Command::new(&pwsh)
        .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-File"])
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("Prepare.ps1"))
        .arg("-Pim")
        .arg(&pim)
        .arg("-Run")
        .arg(id)
        .stderr(Stdio::inherit())
        .output()
        .unwrap();
    assert!(result.status.success());
    let sid = String::from_utf8(result.stdout).unwrap();
    assert!(sid.starts_with("S-1-") && sid[4..].bytes().all(|b| b.is_ascii_digit() || b == b'-'));
    let _assets = pins::retain(&base, &pim);
    for case in ["legacy", "oversize", "weak", "redirect"] {
        let project = Project::acquire(&base.join(case), &sid);
        let _root = project.locked();
        assert!(project.snapshot(Read::Adoption).is_none());
        let legacy = project.snapshot(Read::LegacyInspection);
        if case == "legacy" {
            assert_eq!(legacy.unwrap().1.len() as u64, MAX_RECOVERY_STATE);
        } else {
            assert!(legacy.is_none());
        }
        println!("{case} passed");
    }
    for case in ["abort", "decline", "create", "replace"] {
        run_case(&base, &pwsh, &sid, case);
    }
}
