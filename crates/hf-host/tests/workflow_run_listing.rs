//! Replay bounded workflow listing against pages recorded from the Python catalog.

use std::cell::RefCell;
use std::convert::Infallible;
use std::ops::ControlFlow;

use hf_application::workflow::ports::DefinitionCodec;
use hf_application::workflow_run::meta::RunMeta;
use hf_application::workflow_run::page::related_headers;
use hf_application::workflow_run::ports::{RunCounts, RunHeaderRow, RunHeaderRows, RunKey};
use hf_domain::workflow::json::{Json, JsonObject};
use hf_host::workflow_catalog::HostCodec;
use hf_interfaces::workflow::json_render::{Style, render};
use hf_interfaces::workflow::json_text::{Limits, parse_with};
use hf_interfaces::workflow_run::list_page::{ListFailure, PageSelection, list_run_page};

const CORPUS: &str = include_str!("fixtures/workflow_p18a/listing.json");
const PROVENANCE: &str = include_str!("fixtures/workflow_p18a/PROVENANCE-listing.json");
const SCOPE: &str = "p18a-listing";
const DIFFERENCES: &[(i64, &str)] = &[
    (
        4,
        "ready workflow catalog state for pages; omit blocked state for lookups and retain healthy named headers",
    ),
    (7, "unknown names omit Python's spelling suggestions"),
    (10, "refuse cursors with a byte order mark"),
];

fn required<T>(value: Option<T>) -> T {
    value.unwrap_or_else(|| unreachable!("missing listing fixture value"))
}

fn parse(source: &str) -> Json {
    parse_with(
        source,
        Limits {
            max_bytes: 1_500_000,
            max_depth: 80,
        },
    )
    .unwrap_or_else(|error| unreachable!("invalid listing fixture: {error:?}"))
}

fn array(value: &Json) -> &[Json] {
    required(value.as_array().map(Vec::as_slice))
}

fn object(value: &Json) -> &JsonObject {
    required(value.as_object())
}

fn string(value: &Json) -> &str {
    required(value.as_str())
}

fn get<'a>(value: &'a Json, key: &str) -> &'a Json {
    required(object(value).get(key))
}

fn number(value: &Json) -> i64 {
    required(required(value.as_int()).to_i64())
}

fn usize_value(value: &Json) -> usize {
    required(usize::try_from(number(value)).ok())
}

fn strings(value: &Json) -> Vec<String> {
    array(value)
        .iter()
        .map(|item| string(item).to_owned())
        .collect()
}

fn digest(document: &Json) -> String {
    HostCodec.sha256_hex(render(document, Style::Line).as_bytes())
}

struct Rows<'a> {
    ordered: Vec<(usize, &'a Json)>,
    counts: RunCounts,
    walks: RefCell<Vec<(usize, usize)>>,
}

fn row(recipe: &Json, index: usize) -> RunHeaderRow {
    let mut header = object(get(recipe, "header")).clone();
    let run_id = format!("run-{index:04}");
    if header.contains_key("workflow_run_id") {
        header.insert("workflow_run_id", Json::text(&run_id));
    }
    let meta = get(recipe, "meta");
    RunHeaderRow {
        key: RunKey {
            run_id,
            created_at: stamp(recipe),
        },
        header,
        meta: RunMeta {
            workflow_id: get(meta, "workflow_id").as_str().map(str::to_owned),
            repo_path: string(get(meta, "repo_path")).to_owned(),
            name_folded: string(get(meta, "name_folded")).to_owned(),
            is_root: required(get(meta, "is_root").as_bool()),
        },
        stored_bytes: usize_value(get(recipe, "stored_bytes")),
    }
}

impl<'a> Rows<'a> {
    fn new(recipes: &'a [Json]) -> Self {
        let mut ordered = Vec::new();
        for recipe in recipes {
            ordered.extend(
                (usize_value(get(recipe, "first"))..usize_value(get(recipe, "last")))
                    .map(|index| (index, recipe)),
            );
        }
        ordered.sort_by(|left, right| {
            stamp(right.1)
                .total_cmp(&stamp(left.1))
                .then_with(|| right.0.cmp(&left.0))
        });
        let mut counts = RunCounts {
            active: 0,
            active_roots: 0,
            attention_roots: 0,
            placeholders: false,
        };
        for &(_, recipe) in &ordered {
            let header = object(get(recipe, "header"));
            counts.placeholders |=
                header.get("needs_direct_lookup").and_then(Json::as_bool) == Some(true);
            if get(recipe, "active").as_bool() == Some(true) {
                counts.active += 1;
                if header
                    .get("parent_workflow_run_id")
                    .is_none_or(Json::is_null)
                {
                    counts.active_roots += 1;
                    counts.attention_roots += u64::from(matches!(
                        header.get("status").and_then(Json::as_str),
                        Some("needs_input" | "needs_attention")
                    ));
                }
            }
        }
        Self {
            ordered,
            counts,
            walks: RefCell::new(Vec::new()),
        }
    }
}

fn stamp(recipe: &Json) -> f64 {
    match get(recipe, "stamp") {
        Json::Float(value) => *value,
        _ => unreachable!("fixture stamp must be a float"),
    }
}

impl RunHeaderRows for Rows<'_> {
    type Failure = Infallible;

    fn walk(
        &self,
        active_only: bool,
        before: Option<&RunKey>,
        limit: usize,
        visit: &mut dyn FnMut(RunHeaderRow) -> ControlFlow<()>,
    ) -> Result<(), Self::Failure> {
        assert!(limit <= 2001);
        let mut visited = 0;
        for &(index, recipe) in self
            .ordered
            .iter()
            .filter(|&&(index, recipe)| {
                (!active_only || get(recipe, "active").as_bool() == Some(true))
                    && before.is_none_or(|key| {
                        stamp(recipe)
                            .total_cmp(&key.created_at)
                            .then_with(|| format!("run-{index:04}").cmp(&key.run_id))
                            .is_lt()
                    })
            })
            .take(limit)
        {
            visited += 1;
            // The provider owns no other materialized row while the visitor is running.
            if visit(row(recipe, index)).is_break() {
                break;
            }
        }
        self.walks.borrow_mut().push((limit, visited));
        Ok(())
    }

    fn header(&self, run_id: &str) -> Result<Option<RunHeaderRow>, Self::Failure> {
        Ok(self
            .ordered
            .iter()
            .find(|&&(index, _)| format!("run-{index:04}") == run_id)
            .map(|&(index, recipe)| row(recipe, index)))
    }

    fn counts(&self) -> Result<RunCounts, Self::Failure> {
        Ok(RunCounts {
            active: self.counts.active,
            active_roots: self.counts.active_roots,
            attention_roots: self.counts.attention_roots,
            placeholders: self.counts.placeholders,
        })
    }
}

fn refusal_text(case: &Json, expected: &str) -> String {
    if object(case).get("difference").is_none() {
        return expected.to_owned();
    }
    assert_eq!(number(get(case, "difference")), DIFFERENCES[1].0);
    let mut remaining = expected;
    let mut result = String::new();
    while let Some((prefix, suffix)) = remaining.split_once(" (did you mean ") {
        result.push_str(prefix);
        remaining = required(suffix.split_once(')')).1;
    }
    result.push_str(remaining);
    result
}

fn page_ids(doc: &JsonObject, key: &str) -> Vec<String> {
    array(required(doc.get(key)))
        .iter()
        .map(|item| string(get(item, "workflow_run_id")).to_owned())
        .collect()
}

fn compare_page(mut doc: JsonObject, expected: &Json, context: &str) -> Option<String> {
    assert_eq!(
        page_ids(&doc, "items"),
        strings(get(expected, "items")),
        "{context}"
    );
    assert_eq!(
        page_ids(&doc, "related_headers"),
        strings(get(expected, "related")),
        "{context}"
    );
    let next = required(doc.get("next_cursor")).as_str().map(str::to_owned);
    doc.insert("next_cursor", Json::Bool(next.is_some()));
    assert_eq!(
        digest(&Json::Object(doc.clone())),
        string(get(expected, "digest")),
        "{context}: ordered page mismatch: {}",
        render(&Json::Object(doc), Style::Line)
    );
    next
}

fn check_walk(rows: &Rows<'_>, expected: &Json, limit: i64, paged: bool) {
    let walks = rows.walks.borrow();
    if paged {
        let bound = if get(expected, "scan").is_null() {
            required(usize::try_from(limit).ok()) + 1
        } else {
            2001
        };
        assert_eq!(walks.len(), 1, "one walk per page");
        assert!(walks[0].0 <= bound && walks[0].1 <= walks[0].0);
        if get(expected, "scan").as_bool() == Some(true) {
            assert_eq!(walks[0].1, 2001);
        }
    } else {
        assert!(walks.is_empty());
    }
}

fn expected_pages(case: &Json) -> &[Json] {
    let pages = array(get(case, "pages"));
    if string(get(case, "group")) == "cursor_bom" {
        assert_eq!(number(get(case, "difference")), DIFFERENCES[2].0);
        assert!(!pages.is_empty(), "Python accepts the BOM cursor");
        return &[];
    }
    if let Some(flags) = object(case).get("python_flags") {
        assert_eq!(number(get(case, "difference")), DIFFERENCES[0].0);
        for (key, expected) in [
            ("counts_complete", false),
            ("history_incomplete", true),
            ("bootstrap_pending", false),
        ] {
            assert_eq!(get(flags, key).as_bool(), Some(expected), "{key}");
        }
    }
    pages
}

fn replay(rows: &Rows<'_>, case: &Json, case_index: usize) {
    let group = string(get(case, "group"));
    let args = object(get(case, "args"));
    let empty = Json::Object(JsonObject::new());
    let filters = args.get("filters").unwrap_or(&empty);
    let active_only = args
        .get("active_only")
        .and_then(Json::as_bool)
        .unwrap_or(false);
    let limit = args.get("limit").map_or(100, number);
    let fields = get(case, "fields");
    let named = args.get("run_ids").map(strings);
    let related = args.get("related_run_id").and_then(Json::as_str);
    let paged = named.is_none() && related.is_none();
    let expected = expected_pages(case);
    let bom = group == "cursor_bom";
    let mut cursor = args.get("cursor").and_then(Json::as_str).map(str::to_owned);
    if get(case, "mismatch").as_bool() == Some(true) {
        cursor = Some(mismatch_cursor(rows));
    }
    let pages = expected
        .iter()
        .map(Some)
        .chain(expected.is_empty().then_some(None));
    for (page_index, expected_page) in pages.enumerate() {
        rows.walks.borrow_mut().clear();
        let selection = if let Some(ids) = &named {
            PageSelection::Named(ids)
        } else if let Some(id) = related {
            PageSelection::Related(id)
        } else {
            PageSelection::Page {
                limit,
                cursor: cursor.as_deref(),
                active_only,
                filters,
            }
        };
        let result = list_run_page(
            &HostCodec,
            rows,
            SCOPE,
            selection,
            (!fields.is_null()).then_some(fields),
        );
        let context = format!("{group} case {case_index}, page {page_index}");
        match result {
            Ok(doc) => {
                let expected_page = expected_page
                    .unwrap_or_else(|| unreachable!("{context}: unexpectedly accepted"));
                check_walk(rows, expected_page, limit, paged);
                if group == "byte_overflow" && page_index == 0 {
                    assert_eq!(
                        rows.walks.borrow()[0].1,
                        array(get(expected_page, "items")).len() + 1
                    );
                }
                cursor = compare_page(doc, expected_page, &context);
                assert_eq!(
                    cursor.is_some(),
                    page_index + 1 < expected.len(),
                    "{context}"
                );
            }
            Err(ListFailure::Refused(reason)) => {
                assert!(expected.is_empty(), "{context}: {}", reason.0);
                assert_eq!(
                    reason.0,
                    if bom {
                        "Invalid listing cursor".to_owned()
                    } else {
                        refusal_text(case, string(get(case, "refusal")))
                    },
                    "{context}"
                );
                assert!(rows.walks.borrow().is_empty(), "{context}");
            }
            Err(ListFailure::Rows(impossible)) => match impossible {},
        }
    }
}

fn mismatch_cursor(rows: &Rows<'_>) -> String {
    let filters = parse(r#"{"status":["running"]}"#);
    let request = PageSelection::Page {
        limit: 1,
        cursor: None,
        active_only: false,
        filters: &filters,
    };
    let Ok(doc) = list_run_page(&HostCodec, rows, SCOPE, request, None) else {
        unreachable!("could not create the source cursor");
    };
    string(required(doc.get("next_cursor"))).to_owned()
}

#[test]
fn workflow_listing_matches_python_catalog_pages() {
    assert_eq!(
        HostCodec.sha256_hex(CORPUS.as_bytes()),
        string(get(get(&parse(PROVENANCE), "sha256"), "listing.json"))
    );
    for scenario in array(&parse(CORPUS)) {
        let rows = Rows::new(array(get(scenario, "recipes")));
        for (index, case) in array(get(scenario, "cases")).iter().enumerate() {
            replay(&rows, case, index);
        }
        if let Some(budget) = object(scenario).get("budget") {
            let ids = strings(get(budget, "ids"));
            let size =
                |header: &JsonObject| render(&Json::Object(header.clone()), Style::Line).len();
            let headers = related_headers(&rows, &ids, usize_value(get(budget, "bytes")), &size)
                .unwrap_or_else(|impossible| match impossible {});
            assert_eq!(
                digest(&Json::Array(
                    headers.headers.into_iter().map(Json::Object).collect()
                )),
                string(get(budget, "digest"))
            );
        }
    }
}
