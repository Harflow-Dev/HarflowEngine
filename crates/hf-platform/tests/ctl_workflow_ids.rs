#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

//! Workflow ids have the form of `uuid.uuid4().hex`: 32 lowercase hex digits, version 4 and
//! variant `10xx`.
use hf_application::workflow::ports::IdSource;
use hf_platform::ctl::workflow_ids::DrawnWorkflowId;

fn assert_uuid4(id: &str) {
    assert_eq!(id.len(), 32, "{id}");
    assert!(
        id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')),
        "{id}"
    );
    assert_eq!(&id[12..13], "4", "version nibble of {id}");
    let variant = u8::from_str_radix(&id[16..17], 16).unwrap();
    assert_eq!(variant & 0b1100, 0b1000, "variant bits of {id}");
}

#[test]
fn every_source_nibble_maps_to_the_version_and_variant() {
    for digit in "0123456789abcdef".chars() {
        let raw: String = std::iter::repeat_n(digit, 32).collect();
        let id = DrawnWorkflowId::from_random_hex(&raw).unwrap();
        assert_uuid4(id.as_str());
        // Only the version nibble and the variant's top two bits are replaced.
        assert_eq!(&id.as_str()[..12], &raw[..12]);
        assert_eq!(&id.as_str()[13..16], &raw[13..16]);
        assert_eq!(&id.as_str()[17..], &raw[17..]);
        let low = u8::from_str_radix(&raw[16..17], 16).unwrap() & 0b11;
        let kept = u8::from_str_radix(&id.as_str()[16..17], 16).unwrap() & 0b11;
        assert_eq!(low, kept, "the variant's low bits are the source's");
    }
}

#[test]
fn a_source_that_is_not_32_lowercase_hex_digits_is_refused() {
    for raw in [
        "",
        "0",
        &"0".repeat(31),
        &"0".repeat(33),
        &"A".repeat(32),
        &"g".repeat(32),
        &format!("{}-{}", "0".repeat(15), "0".repeat(16)),
    ] {
        assert!(DrawnWorkflowId::from_random_hex(raw).is_none(), "{raw:?}");
    }
}

#[test]
fn an_id_source_gives_the_one_drawn_id_every_time() {
    let id = DrawnWorkflowId::from_random_hex(&"1".repeat(32)).unwrap();
    assert_eq!(id.workflow_id(), id.workflow_id());
    assert_eq!(id.workflow_id(), id.as_str());
}

#[test]
fn drawn_ids_have_the_shape_and_do_not_repeat() {
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..200 {
        let id = DrawnWorkflowId::draw().expect("the random source is readable");
        assert_uuid4(id.as_str());
        assert!(
            seen.insert(id.as_str().to_string()),
            "an id was drawn twice"
        );
    }
}
