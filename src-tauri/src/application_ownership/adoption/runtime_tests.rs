use super::*;
use std::os::unix::fs::symlink;

#[test]
#[ignore = "requires private root-owned or operator-owned path ancestors"]
fn missing_installed_runtime_does_not_leave_scratch() {
    let root = tempfile::tempdir().unwrap();
    let installation = root.path().join("install");
    let app_data = root.path().join("app-data");
    fs::create_dir(&installation).unwrap();
    fs::create_dir(&app_data).unwrap();
    assert!(Directory::open(app_data.clone(), false).is_some());
    assert!(Runtime::enroll(&installation, &app_data).is_none());
    assert!(fs::read_dir(&app_data).unwrap().next().is_none());
}

#[test]
#[ignore = "requires the measured installer resource staging"]
fn enrolls_verified_installer_resources_and_removes_owned_scratch() {
    let installation =
        PathBuf::from(std::env::var_os("AZD_GUI_TEST_ADOPTION_INSTALLATION").unwrap());
    let app_data = tempfile::tempdir().unwrap();
    let runtime = Runtime::enroll(&installation, app_data.path()).unwrap();
    let provision =
        Provision::from_reviewed_package(runtime.clone(), &installation.join("producer")).unwrap();
    let (producer, worker) = provision.issue().unwrap();
    let project = tempfile::tempdir().unwrap();
    let dir = runtime.workspace(project.path()).unwrap();
    for (name, bytes) in producer.files().chain([("worker.ps1", BOOTSTRAP)]) {
        stage(dir.path(), name, bytes).unwrap();
    }
    assert!(runtime.launch(dir.path()).is_some());
    drop(dir);
    drop(worker);
    drop(runtime);
    assert!(fs::read_dir(app_data.path()).unwrap().next().is_none());
}

// Small inert byte fixture. Only validate identities, never execute it.
#[test]
#[ignore = "requires a private, non-shared Linux temp root"]
fn reject_unapproved_displaced_replaced_and_overlapping_installations() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let scratch = root.path().join("scratch");
    let moved = root.path().join("moved");
    for dir in [&home, &scratch] {
        fs::create_dir(dir).unwrap();
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let fill = || {
        for name in RUNTIME_FILES.into_iter().chain(["extra.dll"]) {
            fs::write(home.join(name), name).unwrap();
        }
        fs::set_permissions(home.join("pwsh"), fs::Permissions::from_mode(0o700)).unwrap();
    };
    fill();
    let admission = || Admission {
        executable: home.join("pwsh"),
        distribution_sha256: "31bd699cc10ef77defed8651288cad2f433fd2144c590747f4667a03bbafc322"
            .into(),
        scratch: scratch.clone(),
    };
    assert!(Runtime::validate(Admission {
        distribution_sha256: "0".repeat(64),
        ..admission()
    })
    .is_none());
    assert!(Runtime::validate(Admission {
        executable: "pwsh".into(),
        ..admission()
    })
    .is_none());
    assert!(Runtime::validate(Admission {
        scratch: home.clone(),
        ..admission()
    })
    .is_none());
    let runtime = Runtime::validate(admission()).unwrap();
    assert!(runtime.workspace(root.path()).is_none());
    assert!(runtime.workspace(&scratch.join("project")).is_none());
    fs::rename(&home, &moved).unwrap();
    assert!(runtime.check().is_none());
    symlink(&moved, &home).unwrap();
    assert!(Runtime::validate(admission()).is_none());
    assert!(runtime.check().is_none());
    fs::remove_file(&home).unwrap();
    fs::create_dir(&home).unwrap();
    fill();
    assert!(runtime.check().is_none());
    for name in ["pwsh", "System.Management.Automation.dll", "extra.dll"] {
        let runtime = Runtime::validate(admission()).unwrap();
        let file = home.join(name);
        let replacement = root.path().join("new");
        fs::copy(&file, &replacement).unwrap();
        fs::rename(replacement, &file).unwrap();
        assert!(runtime.check().is_none());
    }
    let runtime = Runtime::validate(admission()).unwrap();
    fs::write(home.join("extra.dll"), "EXTRA.DLL").unwrap();
    assert!(runtime.check().is_none());
    assert!(Runtime::validate(admission()).is_none());
    fill();
    let runtime = Runtime::validate(admission()).unwrap();
    fs::set_permissions(&scratch, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(runtime.check().is_none());
    assert!(Runtime::validate(admission()).is_none());
    fs::rename(&scratch, root.path().join("old")).unwrap();
    fs::create_dir(&scratch).unwrap();
    fs::set_permissions(&scratch, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(runtime.check().is_none());
}

#[test]
#[ignore = "requires the complete offline Linux 7.6.6 fixture and pinned PIM package"]
fn reject_missing_runtime_package_drift_and_staged_substitution() {
    let path = PathBuf::from(std::env::var_os("AZD_GUI_TEST_ADOPTION_PIN_DIR").unwrap());
    let assets = ASSETS.map(|(name, _, _)| fs::read(path.join(name)).unwrap());
    assert!(Provision::new(None, assets.clone()).is_none());
    let runtime = fixture();
    for i in 0..4 {
        let mut bad = assets.clone();
        bad[i][0] ^= 1;
        assert!(Provision::new(Some(runtime.clone()), bad).is_none());
    }
    let package = tempfile::tempdir().unwrap();
    for ((name, _, _), bytes) in ASSETS.into_iter().zip(&assets) {
        fs::write(package.path().join(name), bytes).unwrap();
    }
    let entry = package.path().join(ASSETS[0].0);
    let provision = Provision::from_reviewed_package(runtime.clone(), package.path()).unwrap();
    fs::remove_file(&entry).unwrap();
    symlink(path.join(ASSETS[0].0), &entry).unwrap();
    assert!(Provision::from_reviewed_package(runtime.clone(), package.path()).is_none());
    fs::remove_file(&entry).unwrap();
    fs::write(&entry, vec![0; ASSETS[0].1 + 1]).unwrap();
    assert!(Provision::from_reviewed_package(runtime.clone(), package.path()).is_none());
    drop(package);
    let (producer, _worker) = provision.issue().unwrap();
    for ((_, measured), expected) in producer.files().zip(&assets) {
        assert_eq!(measured, expected);
    }
    let project = tempfile::tempdir().unwrap();
    let dir = runtime.workspace(project.path()).unwrap();
    for (name, bytes) in producer.files().chain([("worker.ps1", BOOTSTRAP)]) {
        stage(dir.path(), name, bytes).unwrap();
    }
    assert!(runtime.launch(dir.path()).is_some());
    for (name, bytes) in producer.files().chain([("worker.ps1", BOOTSTRAP)]) {
        let mut bad = bytes.to_vec();
        bad[0] ^= 1;
        fs::remove_file(dir.path().join(name)).unwrap();
        stage(dir.path(), name, &bad).unwrap();
        assert!(runtime.launch(dir.path()).is_none());
        fs::remove_file(dir.path().join(name)).unwrap();
        stage(dir.path(), name, bytes).unwrap();
    }
    stage(dir.path(), "extra.dll", b"extra").unwrap();
    assert!(runtime.launch(dir.path()).is_none());
}
