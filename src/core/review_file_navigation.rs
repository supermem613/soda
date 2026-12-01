use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use icu_collator::{options::CollatorOptions, CollatorBorrowed, CollatorPreferences};
use icu_locale::Locale;
use serde_json::Value;
use sys_locale::get_locale;

fn parse_host_locale(locale_name: Option<&str>) -> Result<Locale, ReviewFileNavigationError> {
    let Some(raw) = locale_name.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(Locale::UNKNOWN);
    };
    let without_codeset = raw.split('.').next().unwrap_or(raw);
    let base = without_codeset.split('@').next().unwrap_or(without_codeset);
    if base.is_empty() || base.eq_ignore_ascii_case("C") || base.eq_ignore_ascii_case("POSIX") {
        return Ok(Locale::UNKNOWN);
    }
    let normalized = base.replace('_', "-");
    normalized.parse::<Locale>().map_err(|error| {
        ReviewFileNavigationError::Collation(format!("invalid host locale {raw:?}: {error:?}"))
    })
}

fn collator_for_host_locale(
    locale_name: Option<&str>,
) -> Result<CollatorBorrowed<'static>, ReviewFileNavigationError> {
    let locale = parse_host_locale(locale_name)?;
    let preferences: CollatorPreferences = locale.into();
    CollatorBorrowed::try_new(preferences, CollatorOptions::default()).map_err(|error| {
        ReviewFileNavigationError::Collation(format!("collator setup failed: {error:?}"))
    })
}

pub(crate) fn task_collator() -> Result<CollatorBorrowed<'static>, ReviewFileNavigationError> {
    let locale_name = get_locale();
    collator_for_host_locale(locale_name.as_deref())
}

pub(crate) fn is_ecmascript_whitespace(character: char) -> bool {
    matches!(
        character,
        '\u{0009}'
            | '\u{000a}'
            | '\u{000b}'
            | '\u{000c}'
            | '\u{000d}'
            | '\u{0020}'
            | '\u{00a0}'
            | '\u{1680}'
            | '\u{2000}'
            ..='\u{200a}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
    )
}

pub(crate) fn number_value(value: &Value) -> Option<f64> {
    if let Some(number) = value.as_f64() {
        return number.is_finite().then_some(number);
    }
    let value = value.as_str()?.trim_matches(is_ecmascript_whitespace);
    if value.is_empty() {
        return None;
    }
    let parsed = if let Some(digits) = value
        .strip_prefix("0x")
        .or_else(|| value.strip_prefix("0X"))
    {
        parse_radix_number(digits, 16)
    } else if let Some(digits) = value
        .strip_prefix("0b")
        .or_else(|| value.strip_prefix("0B"))
    {
        parse_radix_number(digits, 2)
    } else if let Some(digits) = value
        .strip_prefix("0o")
        .or_else(|| value.strip_prefix("0O"))
    {
        parse_radix_number(digits, 8)
    } else {
        value.parse::<f64>().ok()
    }?;
    parsed.is_finite().then_some(parsed)
}

fn parse_radix_number(digits: &str, radix: u32) -> Option<f64> {
    if digits.is_empty() {
        return None;
    }
    let bits_per_digit = radix.trailing_zeros() as usize;
    let mut first = None;
    let mut significant_digits = 0usize;
    for digit in digits.chars() {
        let value = digit.to_digit(radix)?;
        if value != 0 || first.is_some() {
            first.get_or_insert(value);
            significant_digits += 1;
        }
    }
    let first = match first {
        Some(first) => first,
        None => return Some(0.0),
    };
    let leading_bits = (32 - first.leading_zeros()) as usize;
    let exponent = leading_bits
        .checked_add((significant_digits - 1).checked_mul(bits_per_digit)?)?
        .checked_sub(1)?;
    if exponent > 1023 {
        return Some(f64::INFINITY);
    }
    let mut significand = 0u64;
    let mut kept = 0;
    let mut guard = false;
    let mut sticky = false;
    let mut started = false;
    for digit in digits.chars() {
        let value = digit.to_digit(radix)?;
        if !started && value == 0 {
            continue;
        }
        started = true;
        let width = if significand == 0 && kept == 0 {
            (32 - value.leading_zeros()) as usize
        } else {
            bits_per_digit
        };
        for shift in (0..width).rev() {
            let bit = (value >> shift) & 1;
            if kept < 53 {
                significand = (significand << 1) | u64::from(bit);
                kept += 1;
            } else if kept == 53 {
                guard = bit != 0;
                kept += 1;
            } else {
                sticky |= bit != 0;
            }
        }
    }
    if kept < 53 {
        significand <<= 53 - kept;
    }
    if guard && (sticky || significand & 1 != 0) {
        significand += 1;
    }
    let mut exponent = exponent;
    if significand == 1 << 53 {
        significand >>= 1;
        exponent += 1;
    }
    if exponent > 1023 {
        return Some(f64::INFINITY);
    }
    Some(f64::from_bits(
        ((exponent as u64 + 1023) << 52) | (significand & ((1 << 52) - 1)),
    ))
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ReviewFileIndexEntry {
    pub id: String,
    pub path: String,
    pub cl: String,
    pub action: String,
    pub name: String,
    pub path_context: String,
    pub additions: Option<f64>,
    pub deletions: Option<f64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ReviewFileIndex {
    pub files: Vec<ReviewFileIndexEntry>,
    pub total: usize,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct FilteredReviewFileIndex {
    pub files: Vec<ReviewFileIndexEntry>,
    pub total: usize,
    pub visible: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReviewFileNavigationError {
    Collation(String),
}

impl fmt::Display for ReviewFileNavigationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Collation(message) => formatter.write_str(message),
        }
    }
}

impl std::error::Error for ReviewFileNavigationError {}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ReviewPathTreeFile {
    pub name: String,
    pub path: String,
    pub entry: ReviewFileIndexEntry,
    pub additions: f64,
    pub deletions: f64,
    pub file_count: usize,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ReviewPathTreeDir {
    pub name: String,
    pub path: String,
    pub children: Vec<ReviewPathTreeNode>,
    pub additions: f64,
    pub deletions: f64,
    pub file_count: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ReviewPathTreeNode {
    Dir(ReviewPathTreeDir),
    File(ReviewPathTreeFile),
}

#[derive(Clone, Debug, PartialEq)]
pub enum ReviewPathTreeFlatRow {
    Dir {
        depth: usize,
        path: String,
        name: String,
        expanded: bool,
        additions: f64,
        deletions: f64,
        file_count: usize,
    },
    File {
        depth: usize,
        path: String,
        name: String,
        entry: ReviewFileIndexEntry,
        additions: f64,
        deletions: f64,
    },
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct FlattenReviewPathTreeOptions {
    pub expand_all: bool,
    pub expanded_paths: Option<BTreeSet<String>>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReviewCompletenessStyle {
    Chrome,
    Short,
}

fn navigation_collator() -> Result<CollatorBorrowed<'static>, ReviewFileNavigationError> {
    task_collator().map_err(|error| {
        ReviewFileNavigationError::Collation(format!(
            "could not initialize review file navigation collation: {error}"
        ))
    })
}

fn record_string(record: &Value, key: &str) -> String {
    record
        .as_object()
        .and_then(|record| record.get(key))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

fn review_file_path(record: &Value) -> String {
    record_string(record, "path")
}

fn review_file_cl(record: &Value) -> String {
    let cl = record_string(record, "cl");
    if cl.is_empty() {
        "default".to_owned()
    } else {
        cl
    }
}

fn review_file_action(record: &Value) -> String {
    record_string(record, "action")
}

fn normalize_path(path: &str) -> String {
    path.replace('\\', "/")
}

fn path_name(path: &str) -> String {
    let normalized = normalize_path(path);
    normalized.rsplit('/').next().unwrap_or_default().to_owned()
}

fn path_context(path: &str) -> String {
    let normalized = normalize_path(path);
    match normalized.rfind('/') {
        Some(last_slash) if last_slash > 0 => normalized[..last_slash].to_owned(),
        _ => String::new(),
    }
}

fn review_file_count(record: &Value, key: &str) -> Option<f64> {
    let record = record.as_object()?;
    record.get(key).and_then(number_value).or_else(|| {
        record
            .get("stats")
            .and_then(Value::as_object)
            .and_then(|stats| stats.get(key))
            .and_then(number_value)
    })
}

fn compare_records(
    left: &Value,
    right: &Value,
    collator: &CollatorBorrowed<'static>,
) -> std::cmp::Ordering {
    collator
        .compare(
            &normalize_path(&review_file_path(left)),
            &normalize_path(&review_file_path(right)),
        )
        .then_with(|| collator.compare(&review_file_cl(left), &review_file_cl(right)))
}

pub fn build_review_file_index(
    records: &[Value],
) -> Result<ReviewFileIndex, ReviewFileNavigationError> {
    let collator = navigation_collator()?;
    let mut files = records
        .iter()
        .filter(|record| {
            record
                .as_object()
                .and_then(|record| record.get("kind"))
                .and_then(Value::as_str)
                == Some("file")
        })
        .collect::<Vec<_>>();
    files.sort_by(|left, right| compare_records(left, right, &collator));
    let files = files
        .into_iter()
        .map(|file| {
            let path = review_file_path(file);
            let cl = review_file_cl(file);
            ReviewFileIndexEntry {
                id: format!("{cl}\n{path}"),
                path: path.clone(),
                cl,
                action: review_file_action(file),
                name: path_name(&path),
                path_context: path_context(&path),
                additions: review_file_count(file, "additions"),
                deletions: review_file_count(file, "deletions"),
            }
        })
        .collect::<Vec<_>>();
    Ok(ReviewFileIndex {
        total: files.len(),
        files,
    })
}

pub fn create_review_file_identifier(record: &Value) -> String {
    format!("{}\n{}", review_file_cl(record), review_file_path(record))
}

fn normalize_query(query: &str) -> String {
    query.trim_matches(is_ecmascript_whitespace).to_lowercase()
}

pub fn review_file_matches_query(entry: &ReviewFileIndexEntry, query: &str) -> bool {
    let needle = normalize_query(query);
    if needle.is_empty() {
        return true;
    }
    [
        &entry.path,
        &entry.name,
        &entry.path_context,
        &entry.cl,
        &entry.action,
        &entry.id,
    ]
    .iter()
    .any(|value| value.to_lowercase().contains(&needle))
}

pub fn filter_review_file_index(index: &ReviewFileIndex, query: &str) -> FilteredReviewFileIndex {
    let files = index
        .files
        .iter()
        .filter(|entry| review_file_matches_query(entry, query))
        .cloned()
        .collect::<Vec<_>>();
    FilteredReviewFileIndex {
        visible: files.len(),
        total: index.total,
        files,
    }
}

struct MutableDir {
    name: String,
    path: String,
    dirs: BTreeMap<String, MutableDir>,
    files: Vec<ReviewPathTreeFile>,
}

impl MutableDir {
    fn new(name: String, path: String) -> Self {
        Self {
            name,
            path,
            dirs: BTreeMap::new(),
            files: Vec::new(),
        }
    }
}

fn normalize_tree_path(path: &str) -> String {
    normalize_path(path).trim_start_matches('/').to_owned()
}

fn count_or_zero(value: Option<f64>) -> f64 {
    value.filter(|value| value.is_finite()).unwrap_or(0.0)
}

fn tree_node_name(node: &ReviewPathTreeNode) -> &str {
    match node {
        ReviewPathTreeNode::Dir(dir) => &dir.name,
        ReviewPathTreeNode::File(file) => &file.name,
    }
}

fn freeze_dir(node: MutableDir, collator: &CollatorBorrowed<'static>) -> ReviewPathTreeDir {
    let mut children = node
        .dirs
        .into_values()
        .map(|dir| ReviewPathTreeNode::Dir(freeze_dir(dir, collator)))
        .chain(node.files.into_iter().map(ReviewPathTreeNode::File))
        .collect::<Vec<_>>();
    children.sort_by(|left, right| {
        collator
            .compare(tree_node_name(left), tree_node_name(right))
            .then_with(|| match (left, right) {
                (ReviewPathTreeNode::Dir(_), ReviewPathTreeNode::File(_)) => {
                    std::cmp::Ordering::Less
                }
                (ReviewPathTreeNode::File(_), ReviewPathTreeNode::Dir(_)) => {
                    std::cmp::Ordering::Greater
                }
                (ReviewPathTreeNode::File(left), ReviewPathTreeNode::File(right)) => {
                    collator.compare(&left.entry.cl, &right.entry.cl)
                }
                _ => std::cmp::Ordering::Equal,
            })
    });
    let additions = children.iter().map(tree_node_additions).sum::<f64>();
    let deletions = children.iter().map(tree_node_deletions).sum::<f64>();
    let file_count = children.iter().map(tree_node_file_count).sum();
    ReviewPathTreeDir {
        name: node.name,
        path: node.path,
        children,
        additions,
        deletions,
        file_count,
    }
}

fn tree_node_additions(node: &ReviewPathTreeNode) -> f64 {
    match node {
        ReviewPathTreeNode::Dir(dir) => dir.additions,
        ReviewPathTreeNode::File(file) => file.additions,
    }
}

fn tree_node_deletions(node: &ReviewPathTreeNode) -> f64 {
    match node {
        ReviewPathTreeNode::Dir(dir) => dir.deletions,
        ReviewPathTreeNode::File(file) => file.deletions,
    }
}

fn tree_node_file_count(node: &ReviewPathTreeNode) -> usize {
    match node {
        ReviewPathTreeNode::Dir(dir) => dir.file_count,
        ReviewPathTreeNode::File(file) => file.file_count,
    }
}

pub fn build_review_path_tree(
    entries: &[ReviewFileIndexEntry],
) -> Result<ReviewPathTreeDir, ReviewFileNavigationError> {
    let mut root = MutableDir::new(String::new(), String::new());
    for entry in entries {
        let normalized = normalize_tree_path(&entry.path);
        let segments = normalized
            .split('/')
            .filter(|segment| !segment.is_empty())
            .collect::<Vec<_>>();
        if segments.is_empty() {
            continue;
        }
        let mut cursor = &mut root;
        for segment in &segments[..segments.len() - 1] {
            let child_path = if cursor.path.is_empty() {
                (*segment).to_owned()
            } else {
                format!("{}/{}", cursor.path, segment)
            };
            cursor = cursor
                .dirs
                .entry((*segment).to_owned())
                .or_insert_with(|| MutableDir::new((*segment).to_owned(), child_path));
        }
        let name = segments[segments.len() - 1].to_owned();
        cursor.files.push(ReviewPathTreeFile {
            name,
            path: normalized,
            entry: entry.clone(),
            additions: count_or_zero(entry.additions),
            deletions: count_or_zero(entry.deletions),
            file_count: 1,
        });
    }
    let collator = navigation_collator()?;
    Ok(freeze_dir(root, &collator))
}

fn filter_tree_node(node: &ReviewPathTreeNode, query: &str) -> Option<ReviewPathTreeNode> {
    match node {
        ReviewPathTreeNode::File(file) => {
            review_file_matches_query(&file.entry, query).then(|| node.clone())
        }
        ReviewPathTreeNode::Dir(dir) => {
            let children = dir
                .children
                .iter()
                .filter_map(|child| filter_tree_node(child, query))
                .collect::<Vec<_>>();
            if children.is_empty() {
                return None;
            }
            Some(ReviewPathTreeNode::Dir(ReviewPathTreeDir {
                name: dir.name.clone(),
                path: dir.path.clone(),
                additions: children.iter().map(tree_node_additions).sum(),
                deletions: children.iter().map(tree_node_deletions).sum(),
                file_count: children.iter().map(tree_node_file_count).sum(),
                children,
            }))
        }
    }
}

pub fn filter_review_path_tree(root: &ReviewPathTreeDir, query: &str) -> ReviewPathTreeDir {
    match filter_tree_node(&ReviewPathTreeNode::Dir(root.clone()), query) {
        Some(ReviewPathTreeNode::Dir(dir)) => dir,
        _ => ReviewPathTreeDir {
            name: root.name.clone(),
            path: root.path.clone(),
            children: Vec::new(),
            additions: 0.0,
            deletions: 0.0,
            file_count: 0,
        },
    }
}

fn is_expanded(path: &str, options: &FlattenReviewPathTreeOptions) -> bool {
    if options.expand_all {
        return true;
    }
    match &options.expanded_paths {
        Some(expanded_paths) => expanded_paths.contains(path),
        None => path.is_empty(),
    }
}

pub fn flatten_review_path_tree(
    root: &ReviewPathTreeDir,
    options: FlattenReviewPathTreeOptions,
) -> Vec<ReviewPathTreeFlatRow> {
    fn walk(
        node: &ReviewPathTreeNode,
        depth: usize,
        options: &FlattenReviewPathTreeOptions,
        rows: &mut Vec<ReviewPathTreeFlatRow>,
    ) {
        match node {
            ReviewPathTreeNode::File(file) => rows.push(ReviewPathTreeFlatRow::File {
                depth,
                path: file.path.clone(),
                name: file.name.clone(),
                entry: file.entry.clone(),
                additions: file.additions,
                deletions: file.deletions,
            }),
            ReviewPathTreeNode::Dir(dir) => {
                let expanded = is_expanded(&dir.path, options);
                rows.push(ReviewPathTreeFlatRow::Dir {
                    depth,
                    path: dir.path.clone(),
                    name: if dir.name.is_empty() {
                        "/".to_owned()
                    } else {
                        dir.name.clone()
                    },
                    expanded,
                    additions: dir.additions,
                    deletions: dir.deletions,
                    file_count: dir.file_count,
                });
                if expanded {
                    for child in &dir.children {
                        walk(child, depth + 1, options, rows);
                    }
                }
            }
        }
    }

    let mut rows = Vec::new();
    for child in &root.children {
        walk(child, 0, &options, &mut rows);
    }
    rows
}

pub fn format_review_file_completeness(
    position: usize,
    total: usize,
    style: ReviewCompletenessStyle,
) -> String {
    if total == 0 {
        return match style {
            ReviewCompletenessStyle::Chrome => "0 of 0 changed files".to_owned(),
            ReviewCompletenessStyle::Short => "NO FILES".to_owned(),
        };
    }
    let position = position.clamp(1, total);
    match style {
        ReviewCompletenessStyle::Chrome => {
            format!("{position} of {total} changed files")
        }
        ReviewCompletenessStyle::Short => format!("FILE {position}/{total}"),
    }
}

pub fn step_review_file_selection(index: usize, total: usize, delta: isize) -> usize {
    if total == 0 {
        return 0;
    }
    let current = index % total;
    if delta >= 0 {
        let step = (delta as usize) % total;
        let remaining = total - step;
        if current >= remaining {
            current - remaining
        } else {
            current + step
        }
    } else {
        let step = delta.unsigned_abs() % total;
        if current >= step {
            current - step
        } else {
            total - (step - current)
        }
    }
}

pub fn format_unmodified_gap_label(count: usize) -> String {
    format!(
        "{count} unmodified line{}",
        if count == 1 { "" } else { "s" }
    )
}

#[cfg(test)]
mod tests {
    use super::collator_for_host_locale;
    use crate::test_support::Required;

    #[test]
    fn posix_and_utf8_host_locales_produce_unicode_collator() {
        for locale in [
            None,
            Some(""),
            Some("C"),
            Some("POSIX"),
            Some("C.UTF-8"),
            Some("en_US.UTF-8"),
            Some("de_DE.UTF-8@euro"),
        ] {
            let collator = collator_for_host_locale(locale).required("create collator");
            let mut files = ["z.txt", "ä.txt", "a.txt"];
            files.sort_by(|left, right| collator.compare(left, right));
            assert_eq!(files, ["a.txt", "ä.txt", "z.txt"], "locale={locale:?}");
        }
    }
}
