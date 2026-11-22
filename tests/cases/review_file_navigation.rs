use std::collections::BTreeSet;

use serde_json::{json, Value};
use soda_rs::review_file_navigation::{
    build_review_file_index, build_review_path_tree, create_review_file_identifier,
    filter_review_file_index, filter_review_path_tree, flatten_review_path_tree,
    format_review_file_completeness, format_unmodified_gap_label, review_file_matches_query,
    step_review_file_selection, FlattenReviewPathTreeOptions, ReviewCompletenessStyle,
    ReviewFileIndexEntry, ReviewPathTreeNode,
};

fn review_bundle() -> Vec<Value> {
    vec![
        json!({ "kind": "meta", "head": "HEAD" }),
        json!({
            "kind": "file",
            "path": "src\\beta.ts",
            "cl": "cl-b",
            "action": "add",
            "additions": 3
        }),
        json!({
            "kind": "file",
            "path": "src/alpha.ts",
            "cl": "",
            "action": "edit",
            "stats": { "additions": 1, "deletions": 2 }
        }),
        json!({
            "kind": "file",
            "path": "src/alpha.ts",
            "cl": "cl-z",
            "action": "delete",
            "deletions": 4
        }),
        json!({ "kind": "merge", "path": "src/conflict.ts" }),
    ]
}

fn tree_entries() -> Vec<ReviewFileIndexEntry> {
    vec![
        ReviewFileIndexEntry {
            id: "default\nsrc/a.ts".to_owned(),
            path: "src/a.ts".to_owned(),
            cl: "default".to_owned(),
            action: "edit".to_owned(),
            name: "a.ts".to_owned(),
            path_context: "src".to_owned(),
            additions: Some(2.0),
            deletions: Some(1.0),
        },
        ReviewFileIndexEntry {
            id: "default\nsrc/a/z.ts".to_owned(),
            path: "src/a/z.ts".to_owned(),
            cl: "default".to_owned(),
            action: "add".to_owned(),
            name: "z.ts".to_owned(),
            path_context: "src/a".to_owned(),
            additions: Some(5.0),
            deletions: Some(0.0),
        },
        ReviewFileIndexEntry {
            id: "feature\ndocs/readme.md".to_owned(),
            path: "docs/readme.md".to_owned(),
            cl: "feature".to_owned(),
            action: "edit".to_owned(),
            name: "readme.md".to_owned(),
            path_context: "docs".to_owned(),
            additions: Some(1.0),
            deletions: Some(1.0),
        },
        ReviewFileIndexEntry {
            id: "feature\nsrc/a.ts".to_owned(),
            path: "src/a.ts".to_owned(),
            cl: "feature".to_owned(),
            action: "edit".to_owned(),
            name: "a.ts".to_owned(),
            path_context: "src".to_owned(),
            additions: Some(3.0),
            deletions: Some(0.0),
        },
    ]
}

#[test]
fn review_file_index_projects_stable_entries() {
    let index = build_review_file_index(&review_bundle()).expect("review file index should build");
    assert_eq!(index.total, 3, "file index must contain three file records");
    assert_eq!(index.files.len(), 3);
    assert_eq!(
        index
            .files
            .iter()
            .map(|entry| entry.id.as_str())
            .collect::<Vec<_>>(),
        vec![
            "cl-z\nsrc/alpha.ts",
            "default\nsrc/alpha.ts",
            "cl-b\nsrc\\beta.ts"
        ]
    );
    assert_eq!(
        create_review_file_identifier(&review_bundle()[1]),
        "cl-b\nsrc\\beta.ts"
    );
    assert_eq!(index.files[1].additions, Some(1.0));
    assert_eq!(index.files[1].deletions, Some(2.0));
}

#[test]
fn review_file_index_uses_unicode_locale_ordering() {
    let records = vec![
        json!({ "kind": "file", "path": "z.txt", "cl": "default" }),
        json!({ "kind": "file", "path": "ä.txt", "cl": "default" }),
        json!({ "kind": "file", "path": "a.txt", "cl": "default" }),
    ];
    let index = build_review_file_index(&records).expect("review file index should build");
    assert_eq!(
        index
            .files
            .iter()
            .map(|entry| entry.path.as_str())
            .collect::<Vec<_>>(),
        vec!["a.txt", "ä.txt", "z.txt"]
    );
}

#[test]
fn review_path_tree_nests_totals_and_orders_same_name_directory_first() {
    let root = build_review_path_tree(&tree_entries()).expect("review path tree should build");
    assert_eq!(
        root.file_count, 4,
        "review path tree must include four file records"
    );
    assert_eq!(root.additions, 11.0);
    assert_eq!(root.deletions, 2.0);

    let src = root
        .children
        .iter()
        .find_map(|node| match node {
            ReviewPathTreeNode::Dir(dir) if dir.name == "src" => Some(dir),
            _ => None,
        })
        .expect("src directory should be present");
    assert_eq!(src.file_count, 3);
    assert_eq!(src.children.len(), 3);
    assert!(matches!(
        &src.children[0],
        ReviewPathTreeNode::Dir(dir) if dir.name == "a"
    ));
    assert!(matches!(
        &src.children[1],
        ReviewPathTreeNode::File(file)
            if file.path == "src/a.ts" && file.entry.cl == "default"
    ));
    assert!(matches!(
        &src.children[2],
        ReviewPathTreeNode::File(file)
            if file.path == "src/a.ts" && file.entry.cl == "feature"
    ));
}

#[test]
fn review_path_tree_filters_and_flattens_expanded_and_collapsed_rows() {
    let root = build_review_path_tree(&tree_entries()).expect("review path tree should build");
    let filtered = filter_review_path_tree(&root, "README");
    assert_eq!(filtered.file_count, 1);
    assert_eq!(filtered.additions, 1.0);
    assert_eq!(filtered.deletions, 1.0);

    let expanded = flatten_review_path_tree(
        &root,
        FlattenReviewPathTreeOptions {
            expand_all: true,
            expanded_paths: None,
        },
    );
    assert_eq!(expanded.len(), 7);
    assert_eq!(
        expanded
            .iter()
            .filter(|row| matches!(
                row,
                soda_rs::review_file_navigation::ReviewPathTreeFlatRow::File { .. }
            ))
            .count(),
        4
    );

    let collapsed = flatten_review_path_tree(
        &root,
        FlattenReviewPathTreeOptions {
            expand_all: false,
            expanded_paths: Some(BTreeSet::from(["".to_owned()])),
        },
    );
    assert_eq!(collapsed.len(), 2);
    assert_eq!(
        collapsed
            .iter()
            .filter(|row| matches!(
                row,
                soda_rs::review_file_navigation::ReviewPathTreeFlatRow::Dir { .. }
            ))
            .count(),
        2
    );
}

#[test]
fn review_file_queries_match_case_insensitive_fields_and_preserve_completeness() {
    let index = build_review_file_index(&review_bundle()).expect("review file index should build");
    let alpha = index
        .files
        .iter()
        .find(|entry| entry.path == "src/alpha.ts")
        .expect("alpha file should be present");
    assert!(review_file_matches_query(alpha, "ALPHA"));
    assert!(review_file_matches_query(alpha, "SRC/"));
    assert!(review_file_matches_query(alpha, "DELETE"));

    let default_alpha = index
        .files
        .iter()
        .find(|entry| entry.path == "src/alpha.ts" && entry.cl == "default")
        .expect("default alpha file should be present");
    assert!(review_file_matches_query(default_alpha, "DEFAULT"));

    let filtered = filter_review_file_index(&index, "BETA");
    assert_eq!(filtered.files.len(), 1);
    assert_eq!(filtered.total, 3);
    assert_eq!(filtered.visible, 1);
}

#[test]
fn review_file_completeness_selection_wraps_and_gap_labels_are_stable() {
    assert_eq!(
        format_review_file_completeness(2, 10, ReviewCompletenessStyle::Chrome),
        "2 of 10 changed files"
    );
    assert_eq!(
        format_review_file_completeness(3, 9, ReviewCompletenessStyle::Short),
        "FILE 3/9"
    );
    assert_eq!(step_review_file_selection(2, 3, 1), 0);
    assert_eq!(step_review_file_selection(0, 3, -1), 2);
    assert_eq!(format_unmodified_gap_label(1), "1 unmodified line");
    assert_eq!(format_unmodified_gap_label(12), "12 unmodified lines");
}
