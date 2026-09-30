use std::collections::BTreeSet;

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ReviewSourceOptions {
    pub c: Option<String>,
    pub stream: Option<String>,
    pub from_diff: Option<String>,
    pub stdin: bool,
    pub m: Option<String>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ReviewSourceState {
    pub current_stream: String,
    pub streams: BTreeSet<String>,
    pub changelists: BTreeSet<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ReviewSourceKind {
    Stream,
    Changelist,
    Commit,
    Dpk,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResolvedReviewSource {
    pub kind: ReviewSourceKind,
    pub id: String,
    pub stream: Option<String>,
    pub c: Option<String>,
    pub dpk_path: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReviewSourceError {
    pub message: String,
    pub hint: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ReviewActiveSource {
    WorkingTree,
    PendingChangelist(String),
    Commit(String),
    Stream(String),
    Dpk(String),
    Captured,
    HistoryWorkingSet,
    HistoryCommit(String),
}

impl ReviewActiveSource {
    pub fn from_resolved(source: Option<&ResolvedReviewSource>) -> Self {
        let Some(source) = source else {
            return Self::WorkingTree;
        };
        match source.kind {
            ReviewSourceKind::Stream => Self::Stream(source.id.clone()),
            ReviewSourceKind::Changelist => Self::PendingChangelist(source.id.clone()),
            ReviewSourceKind::Commit => Self::Commit(source.id.clone()),
            ReviewSourceKind::Dpk => Self::Dpk(source.id.clone()),
        }
    }

    pub fn mutation_authority(
        &self,
        current: &ReviewSourceState,
    ) -> Result<ReviewMutationAuthority, ReviewSourceError> {
        match self {
            Self::WorkingTree | Self::HistoryWorkingSet => Ok(ReviewMutationAuthority::WorkingTree),
            Self::PendingChangelist(id) if current.changelists.contains(id) => {
                Ok(ReviewMutationAuthority::PendingChangelist(id.clone()))
            }
            Self::PendingChangelist(id) => Err(ReviewSourceError {
                message: format!(
                    "soda: review source changelist `{id}` is stale because it is no longer pending."
                ),
                hint: None,
            }),
            Self::Commit(id) => Err(read_only_review_source_error(&format!("commit `{id}`"))),
            Self::Stream(id) => Err(read_only_review_source_error(&format!("stream `{id}`"))),
            Self::Dpk(id) => Err(read_only_review_source_error(&format!("DPK `{id}`"))),
            Self::Captured => Err(read_only_review_source_error("captured input")),
            Self::HistoryCommit(id) => {
                Err(read_only_review_source_error(&format!("history commit `{id}`")))
            }
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ReviewMutationAuthority {
    WorkingTree,
    PendingChangelist(String),
}

fn read_only_review_source_error(source: &str) -> ReviewSourceError {
    ReviewSourceError {
        message: format!("soda: review source {source} is read-only and cannot mutate."),
        hint: None,
    }
}

pub fn assert_review_source_selector(
    command_name: &str,
    target: Option<&str>,
    options: &ReviewSourceOptions,
) -> Result<(), ReviewSourceError> {
    let explicit_selector_count = [
        options.stream.is_some(),
        options.c.is_some(),
        options.stdin,
        options.from_diff.is_some(),
    ]
    .into_iter()
    .filter(|present| *present)
    .count();

    if explicit_selector_count > 1 {
        return Err(ReviewSourceError {
            message: format!(
                "soda: {} source selector conflict: explicit source selectors cannot be combined.",
                command_name
            ),
            hint: Some("Choose one of -s, -c, -i, or -p.".to_owned()),
        });
    }
    if target.is_some() && explicit_selector_count > 0 {
        return Err(ReviewSourceError {
            message: format!(
                "soda: {} source selector conflict: positional target cannot be combined with -s, -c, -i, or -p.",
                command_name
            ),
            hint: Some(
                "Choose either a positional target or an explicit source selector, but not both."
                    .to_owned(),
            ),
        });
    }
    Ok(())
}

pub fn resolve_review_source(
    target: Option<&str>,
    options: &ReviewSourceOptions,
    state: &ReviewSourceState,
) -> Option<ResolvedReviewSource> {
    if target.is_none() {
        if let Some(stream) = options
            .stream
            .as_deref()
            .filter(|stream| !stream.is_empty())
        {
            let stream_id = if stream == "." {
                state.current_stream.clone()
            } else {
                stream.to_owned()
            };
            return Some(ResolvedReviewSource {
                kind: ReviewSourceKind::Stream,
                id: stream_id,
                stream: Some(stream.to_owned()),
                c: None,
                dpk_path: None,
            });
        }
        if let Some(changelist) = options
            .c
            .as_deref()
            .filter(|changelist| !changelist.is_empty())
        {
            let kind = if state.changelists.contains(changelist) {
                ReviewSourceKind::Changelist
            } else {
                ReviewSourceKind::Commit
            };
            return Some(ResolvedReviewSource {
                kind,
                id: changelist.to_owned(),
                stream: None,
                c: Some(changelist.to_owned()),
                dpk_path: None,
            });
        }
        return None;
    }

    let target = target.expect("target was checked above");
    if target == "." {
        return Some(ResolvedReviewSource {
            kind: ReviewSourceKind::Stream,
            id: state.current_stream.clone(),
            stream: Some(target.to_owned()),
            c: None,
            dpk_path: None,
        });
    }
    if state.streams.contains(target) {
        return Some(ResolvedReviewSource {
            kind: ReviewSourceKind::Stream,
            id: target.to_owned(),
            stream: Some(target.to_owned()),
            c: None,
            dpk_path: None,
        });
    }
    if state.changelists.contains(target) {
        return Some(ResolvedReviewSource {
            kind: ReviewSourceKind::Changelist,
            id: target.to_owned(),
            stream: None,
            c: Some(target.to_owned()),
            dpk_path: None,
        });
    }
    Some(ResolvedReviewSource {
        kind: ReviewSourceKind::Commit,
        id: target.to_owned(),
        stream: None,
        c: Some(target.to_owned()),
        dpk_path: None,
    })
}

pub fn resolve_review_history_depth(options: &ReviewSourceOptions) -> f64 {
    let Some(value) = options.m.as_deref() else {
        return 25.0;
    };
    let Some(parsed) = parse_decimal_prefix(value) else {
        return 25.0;
    };
    if parsed.is_finite() && parsed > 0.0 {
        parsed
    } else {
        25.0
    }
}

pub fn assert_history_depth_alias_only(
    command_name: &str,
    history_alias: bool,
    options: &ReviewSourceOptions,
) -> Result<(), ReviewSourceError> {
    if !history_alias && options.m.is_some() {
        return Err(ReviewSourceError {
            message: format!(
                "soda: sd {} -m applies to the commit-history view opened by `sd {} ...`.",
                command_name, command_name
            ),
            hint: Some(format!(
                "Combine -m with the ... alias, for example `sd {} ... -m 50`.",
                command_name
            )),
        });
    }
    Ok(())
}

pub fn is_review_history_alias(target: Option<&str>) -> bool {
    target == Some("...")
}

fn parse_decimal_prefix(value: &str) -> Option<f64> {
    let value = value.trim_start_matches(crate::review_sessions::is_ecmascript_whitespace);
    let (sign, digits) = match value.as_bytes().first() {
        Some(b'+') => (1.0, &value[1..]),
        Some(b'-') => (-1.0, &value[1..]),
        _ => (1.0, value),
    };
    let digit_count = digits
        .as_bytes()
        .iter()
        .take_while(|byte| byte.is_ascii_digit())
        .count();
    if digit_count == 0 {
        return None;
    }
    let number = digits[..digit_count].parse::<f64>().ok()?;
    Some(sign * number)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state_with_changelist(changelist: &str) -> ReviewSourceState {
        ReviewSourceState {
            current_stream: "main".to_owned(),
            streams: BTreeSet::new(),
            changelists: [changelist.to_owned()].into_iter().collect(),
        }
    }

    fn resolved(kind: ReviewSourceKind, id: &str) -> ResolvedReviewSource {
        ResolvedReviewSource {
            kind,
            id: id.to_owned(),
            stream: None,
            c: None,
            dpk_path: None,
        }
    }

    #[test]
    fn review_source_authority_allows_working_tree() {
        let state = ReviewSourceState::default();

        let source = ReviewActiveSource::from_resolved(None);

        assert_eq!(
            source.mutation_authority(&state),
            Ok(ReviewMutationAuthority::WorkingTree)
        );
    }

    #[test]
    fn review_source_authority_allows_history_initial_working_set() {
        let state = ReviewSourceState::default();

        assert_eq!(
            ReviewActiveSource::HistoryWorkingSet.mutation_authority(&state),
            Ok(ReviewMutationAuthority::WorkingTree)
        );
    }

    #[test]
    fn review_source_authority_allows_exact_pending_changelist() {
        let state = state_with_changelist("123");
        let resolved = resolved(ReviewSourceKind::Changelist, "123");
        let source = ReviewActiveSource::from_resolved(Some(&resolved));

        assert_eq!(
            source.mutation_authority(&state),
            Ok(ReviewMutationAuthority::PendingChangelist("123".to_owned()))
        );
    }

    #[test]
    fn review_source_authority_rejects_stale_pending_changelist() {
        let mut state = state_with_changelist("123");
        let resolved = resolved(ReviewSourceKind::Changelist, "123");
        let source = ReviewActiveSource::from_resolved(Some(&resolved));
        state.changelists.remove("123");

        let error = source.mutation_authority(&state).expect_err("stale source");

        assert_eq!(
            error.message,
            "soda: review source changelist `123` is stale because it is no longer pending."
        );
    }

    #[test]
    fn review_source_authority_does_not_reinterpret_missing_pending_changelist_as_commit() {
        let mut state = state_with_changelist("123");
        let resolved = resolved(ReviewSourceKind::Changelist, "123");
        let source = ReviewActiveSource::from_resolved(Some(&resolved));
        state.changelists.remove("123");

        let error = source.mutation_authority(&state).expect_err("stale source");

        assert_eq!(
            error.message,
            "soda: review source changelist `123` is stale because it is no longer pending."
        );
        assert!(!error.message.contains("read-only"));
    }

    #[test]
    fn review_source_authority_rejects_read_only_sources() {
        let state = state_with_changelist("123");
        let sources = [
            (
                ReviewActiveSource::from_resolved(Some(&resolved(
                    ReviewSourceKind::Commit,
                    "commit-1",
                ))),
                "commit `commit-1`",
            ),
            (
                ReviewActiveSource::from_resolved(Some(&resolved(
                    ReviewSourceKind::Stream,
                    "stream-1",
                ))),
                "stream `stream-1`",
            ),
            (
                ReviewActiveSource::from_resolved(Some(&resolved(ReviewSourceKind::Dpk, "dpk-1"))),
                "DPK `dpk-1`",
            ),
            (ReviewActiveSource::Captured, "captured input"),
            (
                ReviewActiveSource::HistoryCommit("commit-2".to_owned()),
                "history commit `commit-2`",
            ),
        ];

        for (source, description) in sources {
            let error = source.mutation_authority(&state).expect_err(description);

            assert_eq!(
                error.message,
                format!("soda: review source {description} is read-only and cannot mutate.")
            );
        }
    }

    #[test]
    fn review_source_authority_ignores_presentation_flags() {
        let state = ReviewSourceState::default();
        let source = ReviewActiveSource::WorkingTree;

        assert_eq!(
            source.mutation_authority(&state),
            Ok(ReviewMutationAuthority::WorkingTree)
        );
    }
}
