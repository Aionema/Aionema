//! No network, external credentials or model weights. All files are temporary fixtures.
use super::*;
use sha2::{Digest, Sha256};
use std::{cell::RefCell, collections::VecDeque, fs, io::Cursor};

const FIRST: &[u8] = b"synthetic core";
const SECOND: &[u8] = b"synthetic encoder";

fn asset(path: &str, source: Source, remote: &str, content: &[u8]) -> Asset {
    Asset {
        path: path.into(),
        source,
        remote: remote.into(),
        bytes: content.len() as u64,
        sha256: format!("{:x}", Sha256::digest(content)),
    }
}

fn fixture() -> Pins {
    Pins {
        ethos_repo: ETHOS.into(),
        ethos_revision: "a".repeat(40),
        e5_repo: E5.into(),
        e5_revision: "b".repeat(40),
        files: vec![
            asset("ethos/core", Source::Ethos, "core", FIRST),
            asset("e5/nested/model", Source::E5, "model", SECOND),
            asset("e5/config/copy", Source::Ethos, "core", FIRST),
        ],
    }
}

#[derive(Default)]
struct SourceFixture {
    calls: Vec<Url>,
    results: VecDeque<Checked<Vec<u8>>>,
}

impl Fetch for SourceFixture {
    fn get(&mut self, url: &Url, _: u64) -> Checked<Box<dyn Read>> {
        self.calls.push(url.clone());
        let payload = self.results.pop_front().expect("unexpected download")?;
        Ok(Box::new(Cursor::new(payload)))
    }
    fn backoff(&self, _: u32) {}
}

fn success() -> SourceFixture {
    SourceFixture {
        calls: vec![],
        results: VecDeque::from([Ok(FIRST.to_vec()), Ok(SECOND.to_vec())]),
    }
}

fn loaded(root: &Path) -> Checked<()> {
    for (name, expected) in [
        ("ethos/core", FIRST),
        ("e5/nested/model", SECOND),
        ("e5/config/copy", FIRST),
    ] {
        assert_eq!(fs::read(root.join(name)).unwrap(), expected);
    }
    Ok(())
}

fn install_fixture(data: &Path, source: &mut SourceFixture) -> Checked<()> {
    install_from(data, &fixture(), source, |_, _| {}, loaded)
}

#[test]
fn release_pins_are_immutable_and_an_absent_cache_has_no_side_effects() {
    let pins = Pins::embedded().unwrap();
    let (repo, revision, encoder, encoder_revision) = metadata();
    assert_eq!((repo.as_str(), encoder.as_str()), (ETHOS, E5));
    assert_ne!(revision, "0".repeat(40));
    assert_ne!(encoder_revision, "0".repeat(40));
    assert!(pins.files.iter().any(|a| a.path == "ethos/manifest.json"));
    assert!(pins.files.iter().any(|a| a.path == "e5/inventory.json"));
    assert_eq!(
        pins.files
            .iter()
            .filter(|a| matches!(a.source, Source::E5))
            .count(),
        6
    );
    assert_eq!(pins.validate().unwrap(), total_bytes());
    let temp = tempfile::tempdir().unwrap();
    assert!(cached(temp.path()).unwrap().is_none());
    assert!(fs::read_dir(temp.path()).unwrap().next().is_none());
}

#[test]
fn pinned_downloads_reuse_identical_content_and_complete_cache_never_connects() {
    let pins = fixture();
    let temp = tempfile::tempdir().unwrap();
    let data = temp.path();
    let installed = data.join("models").join(pins.directory());
    assert!(disk::lookup(data, &pins, loaded).unwrap().is_none());
    assert!(!data.join("models").exists());
    let mut source = success();
    let progress = RefCell::new(Vec::new());
    install_from(
        data,
        &pins,
        &mut source,
        |n, total| {
            progress.borrow_mut().push((n, total));
            if n < total {
                assert!(!installed.exists());
            }
        },
        |dir| {
            assert!(!installed.exists());
            loaded(dir)
        },
    )
    .unwrap();
    assert_eq!(source.calls.len(), 2);
    assert_eq!(
        source.calls[0].as_str(),
        format!(
            "https://huggingface.co/{ETHOS}/resolve/{}/core",
            "a".repeat(40)
        )
    );
    assert_eq!(
        source.calls[1].as_str(),
        format!(
            "https://huggingface.co/{E5}/resolve/{}/model",
            "b".repeat(40)
        )
    );
    let total = pins.validate().unwrap();
    assert_eq!(progress.borrow().last(), Some(&(total, total)));
    assert!(
        progress
            .borrow()
            .windows(2)
            .all(|pair| pair[0].0 <= pair[1].0)
    );
    loaded(&installed).unwrap();
    assert!(disk::lookup(data, &pins, loaded).unwrap().is_some());
    install_fixture(data, &mut SourceFixture::default()).unwrap();
}

#[test]
fn network_failures_retry_and_restart_resumes_only_verified_files() {
    let temp = tempfile::tempdir().unwrap();
    let data = temp.path();
    let pins = fixture();
    let installed = data.join("models").join(pins.directory());
    let mut source = SourceFixture::default();
    source.results.extend([
        Err(Failure::Status(503)),
        Ok(FIRST.to_vec()),
        Err(Failure::Network),
        Ok(vec![0; SECOND.len() + 1]),
        Ok(vec![0; SECOND.len()]),
    ]);
    assert_eq!(install_fixture(data, &mut source), Err(Failure::Integrity));
    assert_eq!(source.calls.len(), 5);
    assert!(!installed.exists());
    assert!(
        fs::read_dir(data.join("models")).unwrap().all(|e| !e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .ends_with(".part"))
    );
    source.results.push_back(Ok(SECOND.to_vec()));
    assert_eq!(
        install_from(
            data,
            &pins,
            &mut source,
            |_, _| {},
            |_| Err::<(), _>(Failure::Incompatible)
        ),
        Err(Failure::Incompatible)
    );
    assert_eq!(source.calls.len(), 6);
    assert!(!installed.exists());
    install_fixture(data, &mut source).unwrap();
    assert_eq!(source.calls.len(), 6);
    loaded(&installed).unwrap();
}

#[test]
fn an_unmanaged_directory_or_extra_file_is_never_replaced() {
    let pins = fixture();
    for managed in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let data = temp.path();
        let installed = data.join("models").join(pins.directory());
        if managed {
            install_fixture(data, &mut success()).unwrap();
        } else {
            fs::create_dir_all(installed.join("ethos")).unwrap();
        }
        fs::write(installed.join("ethos/core"), b"local copy").unwrap();
        if managed {
            fs::write(installed.join("extra"), b"original").unwrap();
        }
        assert_eq!(
            install_fixture(data, &mut SourceFixture::default()),
            Err(Failure::Conflict)
        );
        assert_eq!(
            fs::read(installed.join("ethos/core")).unwrap(),
            b"local copy"
        );
        if managed {
            assert_eq!(fs::read(installed.join("extra")).unwrap(), b"original");
        }
    }
}

#[test]
fn a_managed_corrupt_installation_is_preserved_and_only_missing_bytes_are_fetched() {
    let temp = tempfile::tempdir().unwrap();
    let data = temp.path();
    let pins = fixture();
    install_fixture(data, &mut success()).unwrap();
    let installed = data.join("models").join(pins.directory());
    let invalid = vec![42; SECOND.len()];
    fs::write(installed.join("e5/nested/model"), &invalid).unwrap();
    assert!(disk::lookup(data, &pins, loaded).unwrap().is_none());
    let mut source = SourceFixture::default();
    source.results.push_back(Err(Failure::Status(404)));
    assert_eq!(
        install_fixture(data, &mut source),
        Err(Failure::Status(404))
    );
    assert_eq!(
        fs::read(installed.join("e5/nested/model")).unwrap(),
        invalid
    );
    source.results.push_back(Ok(SECOND.to_vec()));
    install_fixture(data, &mut source).unwrap();
    assert_eq!(source.calls.len(), 2);
    assert!(
        source
            .calls
            .iter()
            .all(|url| url.path().ends_with("/model"))
    );
    let backup = fs::read_dir(data.join("models"))
        .unwrap()
        .map(|e| e.unwrap())
        .find(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with(".aionema-preserved-")
        })
        .unwrap();
    assert_eq!(
        fs::read(backup.path().join("e5/nested/model")).unwrap(),
        invalid
    );
    loaded(&installed).unwrap();
}

#[test]
fn the_sqlite_reservation_is_exclusive_and_never_opens_unrelated_databases() {
    let temp = tempfile::tempdir().unwrap();
    let models = disk::models(temp.path(), true).unwrap().unwrap();
    let held = disk::lock(&models).unwrap();
    let contender = disk::lock(&models);
    assert!(matches!(contender, Err(Failure::Busy)), "{contender:?}");
    drop(held);
    drop(disk::lock(&models).unwrap());
    let file = models.join(".aionema-hub.lock");
    fs::write(&file, b"local state").unwrap();
    assert!(matches!(disk::lock(&models), Err(Failure::Conflict)));
    assert_eq!(fs::read(file).unwrap(), b"local state");
}

#[test]
fn another_process_cannot_start_a_second_installation_under_the_same_lock() {
    const CHILD: &str = "AIONEMA_HUB_LOCK_FIXTURE_CHILD";
    if std::env::var_os(CHILD).is_some() {
        let models = std::env::current_dir().unwrap();
        assert!(models.join(".aionema-hub.lock").is_file());
        assert!(matches!(disk::lock(&models), Err(Failure::Busy)));
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let models = disk::models(temp.path(), true).unwrap().unwrap();
    let held = disk::lock(&models).unwrap();
    let output=std::process::Command::new(std::env::current_exe().unwrap())
        .current_dir(&models)
        .env(CHILD,"1")
        .arg("--exact")
        .arg("web::hub::tests::another_process_cannot_start_a_second_installation_under_the_same_lock")
        .output().unwrap();
    assert!(
        output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
        "{output:?}"
    );
    drop(held);
    drop(disk::lock(&models).unwrap());
}

#[test]
fn in_file_progress_is_monotone_across_retries_and_finishes_after_validation() {
    let temp = tempfile::tempdir().unwrap();
    let mut pins = fixture();
    let payload = vec![7; 700_000];
    pins.files = vec![asset("ethos/core", Source::Ethos, "core", &payload)];
    let mut source = SourceFixture::default();
    source
        .results
        .extend([Ok(vec![0; 600_000]), Ok(payload.clone())]);
    let records = RefCell::new(Vec::new());
    install_from(
        temp.path(),
        &pins,
        &mut source,
        |n, total| {
            assert_eq!(total, 700_000);
            records.borrow_mut().push(n);
        },
        |dir| {
            assert!(!records.borrow().contains(&700_000));
            assert_eq!(fs::read(dir.join("ethos/core")).unwrap(), payload);
            Ok(())
        },
    )
    .unwrap();
    let values = records.into_inner();
    assert!(values.len() >= 4 && values.windows(2).all(|pair| pair[0] < pair[1]));
    assert_eq!(values.first(), Some(&0));
    assert_eq!(values.last(), Some(&700_000));
}

#[test]
fn no_partial_publication_or_clobber_when_a_destination_appears_while_loading() {
    let temp = tempfile::tempdir().unwrap();
    let data = temp.path();
    let pins = fixture();
    let installed = data.join("models").join(pins.directory());
    let result = install_from(
        data,
        &pins,
        &mut success(),
        |_, _| {},
        |stage| {
            loaded(stage)?;
            fs::create_dir(&installed).unwrap();
            Ok(())
        },
    );
    assert_eq!(result, Err(Failure::Conflict));
    assert!(fs::read_dir(installed).unwrap().next().is_none());
}

#[test]
fn manifest_rejects_untrusted_paths_bad_digests_and_oversized_downloads() {
    for invalid in [
        "/absolute",
        "ethos/../escape",
        "ethos/./file",
        "ethos//file",
        "ethos/foo\\bar",
        "ethos/c:bad",
        "ethos/NUL.txt",
        "etc/file",
        "e5/con",
        "ethos/file?token",
    ] {
        let mut pins = fixture();
        pins.files[0].path = invalid.into();
        assert_eq!(pins.validate(), Err(Failure::Manifest), "{invalid}");
    }
    let mut pins = fixture();
    pins.files[1].path = "ETHOS/core".into();
    assert!(pins.validate().is_err());
    let mut pins = fixture();
    pins.files[1].remote = "https://elsewhere.invalid/file".into();
    assert!(pins.validate().is_err());
    let mut pins = fixture();
    pins.files[1].sha256 = "0".repeat(63);
    assert!(pins.validate().is_err());
    let mut pins = fixture();
    pins.files[0].bytes = MAX_FILE + 1;
    assert!(pins.validate().is_err());
}

#[cfg(unix)]
#[test]
fn local_links_including_lock_files_and_verified_members_are_refused() {
    use std::os::unix::fs::symlink;
    let real = tempfile::tempdir().unwrap();
    let nested = real.path().join("untouched");
    fs::write(&nested, FIRST).unwrap();
    for name in [
        "models",
        "models/.aionema-hub.lock",
        "models/.aionema-hub.lock-wal",
    ] {
        let temp = tempfile::tempdir().unwrap();
        let link = temp.path().join(name);
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        symlink(real.path(), link).unwrap();
        assert_eq!(
            install_fixture(temp.path(), &mut SourceFixture::default()),
            Err(Failure::UnsafePath)
        );
    }
    let temp = tempfile::tempdir().unwrap();
    let data = temp.path();
    let pins = fixture();
    install_fixture(data, &mut success()).unwrap();
    let old = data
        .join("models")
        .join(pins.directory())
        .join("ethos/core");
    fs::remove_file(&old).unwrap();
    symlink(&nested, old).unwrap();
    assert_eq!(disk::lookup(data, &pins, loaded), Err(Failure::UnsafePath));
    assert_eq!(
        install_fixture(data, &mut SourceFixture::default()),
        Err(Failure::UnsafePath)
    );
    assert_eq!(fs::read(nested).unwrap(), FIRST);
}
