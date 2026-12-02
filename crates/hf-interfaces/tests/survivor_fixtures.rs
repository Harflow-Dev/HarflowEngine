#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

//! The vendored task-survivor-report-v1 bundle: digests, and every specimen classified by a
//! port of the HarflowMCP checker against the verdict the manifest records.
mod survivor_support;
use serde_json::Value;
use survivor_support::{FIXTURES, checker, read_fixture, sha256::sha256_hex};

const MANIFEST_DIGEST: &str = "16f8648d27c0be52bd5468bfaad50771e54bf5c4726535c046d1da3219cf2814";

fn manifest() -> Value {
    serde_json::from_slice(&read_fixture("manifest.json")).unwrap()
}

#[test]
fn digest_implementation_matches_known_vectors() {
    assert_eq!(
        sha256_hex(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_eq!(
        sha256_hex(b""),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
}

#[test]
fn manifest_and_every_listed_file_match_the_vendored_digests() {
    let bytes = read_fixture("manifest.json");
    assert_eq!(sha256_hex(&bytes), MANIFEST_DIGEST);
    let recorded = String::from_utf8(read_fixture("manifest.sha256")).unwrap();
    assert_eq!(recorded.trim(), MANIFEST_DIGEST);
    let manifest = manifest();
    let files = manifest["files"].as_array().unwrap();
    assert_eq!(files.len(), 57);
    for file in files {
        let name = file["filename"].as_str().unwrap();
        let data = read_fixture(name);
        assert_eq!(data.len() as u64, file["bytes"].as_u64().unwrap(), "{name}");
        assert_eq!(
            sha256_hex(&data),
            file["sha256"].as_str().unwrap(),
            "{name}"
        );
    }
}

#[test]
fn directory_holds_exactly_the_manifest_files_and_the_digest() {
    let manifest = manifest();
    let mut listed: Vec<String> = manifest["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["filename"].as_str().unwrap().to_owned())
        .collect();
    listed.extend(["manifest.json".into(), "manifest.sha256".into()]);
    listed.sort();
    let mut found: Vec<String> = std::fs::read_dir(FIXTURES)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    found.sort();
    assert_eq!(found, listed);
}

#[test]
fn every_specimen_is_classified_as_the_manifest_records() {
    let manifest = manifest();
    let (mut new_valid, mut new_invalid, mut old) = (0, 0, 0);
    for file in manifest["files"].as_array().unwrap() {
        let name = file["filename"].as_str().unwrap();
        let specimen: Value = serde_json::from_slice(&read_fixture(name)).unwrap();
        let verdict = checker::evaluate(&specimen["document"]);
        let expected = &file["expected"];
        match expected["parse"].as_str().unwrap() {
            "valid" => assert_eq!(
                verdict,
                Ok(expected["state"].as_str().unwrap().to_owned()),
                "{name}"
            ),
            "invalid" => assert_eq!(
                verdict.err(),
                Some(expected["reason"].as_str().unwrap()),
                "{name}"
            ),
            other => panic!("{name}: unexpected parse {other}"),
        }
        match (name.starts_with("new-"), name.starts_with("new-invalid-")) {
            (true, true) => new_invalid += 1,
            (true, false) => new_valid += 1,
            _ => old += usize::from(name == "old-shape-report-still-accepted.json"),
        }
    }
    assert_eq!((new_valid, new_invalid, old), (8, 15, 1));
}

#[test]
fn new_shape_invalid_specimens_cover_every_new_reason_code() {
    let manifest = manifest();
    let mut codes: Vec<&str> = manifest["files"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["filename"].as_str().unwrap().starts_with("new-invalid-"))
        .map(|f| f["expected"]["reason"].as_str().unwrap())
        .collect();
    codes.sort_unstable();
    codes.dedup();
    assert_eq!(codes, ["basis", "final_scan", "placement", "reasons"]);
}

#[test]
fn old_shape_specimens_are_exactly_the_pre_amendment_set() {
    let manifest = manifest();
    let old: Vec<_> = manifest["files"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| !f["filename"].as_str().unwrap().starts_with("new-"))
        .collect();
    assert_eq!(old.len(), 34);
    for file in old {
        let name = file["filename"].as_str().unwrap();
        let specimen: Value = serde_json::from_slice(&read_fixture(name)).unwrap();
        let report = &specimen["document"]["survivors"];
        assert!(report.get("coverage_reasons").is_none(), "{name}");
    }
}
