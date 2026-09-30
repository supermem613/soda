#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GitCompatibilityFamily {
    CleanSmudgeFilters,
    DiffFilters,
    LineEndings,
    LinkedWorktrees,
    SparseWorktrees,
    RebaseStates,
    AlternateIndexes,
    Sha256Repositories,
    GuardAndLifecycleHooks,
    CredentialHelpers,
    SshAuthentication,
    BrowserLaunch,
    EditorLaunch,
    ConfiguredTools,
    ExternalMergeTools,
    CustomGitConfiguration,
    LargeRepositories,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitCompatibilityDisposition {
    Native,
    ApprovedHostBoundary,
    RejectBeforeMutation,
    RawGitBypass,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GitCompatibilityEntry {
    pub family: GitCompatibilityFamily,
    pub disposition: GitCompatibilityDisposition,
    pub evidence: &'static str,
}

static PHASE_18_GIT_COMPATIBILITY: [GitCompatibilityEntry; 17] = [
    GitCompatibilityEntry {
        family: GitCompatibilityFamily::CleanSmudgeFilters,
        disposition: GitCompatibilityDisposition::RejectBeforeMutation,
        evidence: "checkout_form_policy governs clean/smudge filters",
    },
    GitCompatibilityEntry {
        family: GitCompatibilityFamily::DiffFilters,
        disposition: GitCompatibilityDisposition::RejectBeforeMutation,
        evidence: "checkout_form_policy governs diff filters",
    },
    GitCompatibilityEntry {
        family: GitCompatibilityFamily::LineEndings,
        disposition: GitCompatibilityDisposition::Native,
        evidence: "checkout_form_policy governs line endings",
    },
    GitCompatibilityEntry {
        family: GitCompatibilityFamily::LinkedWorktrees,
        disposition: GitCompatibilityDisposition::Native,
        evidence: "native git_engine worktree behavior",
    },
    GitCompatibilityEntry {
        family: GitCompatibilityFamily::SparseWorktrees,
        disposition: GitCompatibilityDisposition::Native,
        evidence: "native git_engine sparse-worktree behavior",
    },
    GitCompatibilityEntry {
        family: GitCompatibilityFamily::RebaseStates,
        disposition: GitCompatibilityDisposition::Native,
        evidence: "native git_engine rebase-state behavior",
    },
    GitCompatibilityEntry {
        family: GitCompatibilityFamily::AlternateIndexes,
        disposition: GitCompatibilityDisposition::Native,
        evidence: "native git_engine in-memory and repository-owned index behavior",
    },
    GitCompatibilityEntry {
        family: GitCompatibilityFamily::Sha256Repositories,
        disposition: GitCompatibilityDisposition::RejectBeforeMutation,
        evidence: "native git_engine object-format behavior",
    },
    GitCompatibilityEntry {
        family: GitCompatibilityFamily::GuardAndLifecycleHooks,
        disposition: GitCompatibilityDisposition::ApprovedHostBoundary,
        evidence: "GIT-INTERLOCK.md governs guard and lifecycle hooks",
    },
    GitCompatibilityEntry {
        family: GitCompatibilityFamily::CredentialHelpers,
        disposition: GitCompatibilityDisposition::ApprovedHostBoundary,
        evidence: "configured HTTPS CredentialHelper handles credentials",
    },
    GitCompatibilityEntry {
        family: GitCompatibilityFamily::SshAuthentication,
        disposition: GitCompatibilityDisposition::Native,
        evidence: "explicit libgit2 SSH credentials",
    },
    GitCompatibilityEntry {
        family: GitCompatibilityFamily::BrowserLaunch,
        disposition: GitCompatibilityDisposition::ApprovedHostBoundary,
        evidence: "opener OS boundary handles browser launch",
    },
    GitCompatibilityEntry {
        family: GitCompatibilityFamily::EditorLaunch,
        disposition: GitCompatibilityDisposition::RawGitBypass,
        evidence: "docs/GIT-COVERAGE.md sends configured editors to raw Git",
    },
    GitCompatibilityEntry {
        family: GitCompatibilityFamily::ConfiguredTools,
        disposition: GitCompatibilityDisposition::RawGitBypass,
        evidence: "docs/GIT-COVERAGE.md sends configured external tools to raw Git",
    },
    GitCompatibilityEntry {
        family: GitCompatibilityFamily::ExternalMergeTools,
        disposition: GitCompatibilityDisposition::RawGitBypass,
        evidence: "docs/GIT-COVERAGE.md sends git mergetool to raw Git",
    },
    GitCompatibilityEntry {
        family: GitCompatibilityFamily::CustomGitConfiguration,
        disposition: GitCompatibilityDisposition::Native,
        evidence: "local config APIs govern custom Git configuration",
    },
    GitCompatibilityEntry {
        family: GitCompatibilityFamily::LargeRepositories,
        disposition: GitCompatibilityDisposition::Native,
        evidence:
            "measured native tree, diff, and chunked blob workloads exceed the soda repository",
    },
];

pub fn phase_18_git_compatibility() -> &'static [GitCompatibilityEntry] {
    &PHASE_18_GIT_COMPATIBILITY
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{HashMap, HashSet};

    #[test]
    fn phase_18_profile_classifies_every_family() {
        let expected: HashSet<_> = [
            GitCompatibilityFamily::CleanSmudgeFilters,
            GitCompatibilityFamily::DiffFilters,
            GitCompatibilityFamily::LineEndings,
            GitCompatibilityFamily::LinkedWorktrees,
            GitCompatibilityFamily::SparseWorktrees,
            GitCompatibilityFamily::RebaseStates,
            GitCompatibilityFamily::AlternateIndexes,
            GitCompatibilityFamily::Sha256Repositories,
            GitCompatibilityFamily::GuardAndLifecycleHooks,
            GitCompatibilityFamily::CredentialHelpers,
            GitCompatibilityFamily::SshAuthentication,
            GitCompatibilityFamily::BrowserLaunch,
            GitCompatibilityFamily::EditorLaunch,
            GitCompatibilityFamily::ConfiguredTools,
            GitCompatibilityFamily::ExternalMergeTools,
            GitCompatibilityFamily::CustomGitConfiguration,
            GitCompatibilityFamily::LargeRepositories,
        ]
        .iter()
        .copied()
        .collect();
        let profile = phase_18_git_compatibility();
        let actual: HashSet<_> = profile.iter().map(|entry| entry.family).collect();

        assert_eq!(
            actual, expected,
            "phase 18 profile must classify every named compatibility family"
        );
        for entry in profile {
            assert_eq!(
                profile
                    .iter()
                    .filter(|candidate| candidate.family == entry.family)
                    .count(),
                1,
                "phase 18 profile must classify each family only once"
            );
            assert!(
                !entry.evidence.trim().is_empty(),
                "phase 18 profile evidence must be non-empty"
            );
        }

        let dispositions: HashMap<_, _> = profile
            .iter()
            .map(|entry| (entry.family, entry.disposition))
            .collect();
        let expected_dispositions = HashMap::from([
            (
                GitCompatibilityFamily::CleanSmudgeFilters,
                GitCompatibilityDisposition::RejectBeforeMutation,
            ),
            (
                GitCompatibilityFamily::DiffFilters,
                GitCompatibilityDisposition::RejectBeforeMutation,
            ),
            (
                GitCompatibilityFamily::LineEndings,
                GitCompatibilityDisposition::Native,
            ),
            (
                GitCompatibilityFamily::LinkedWorktrees,
                GitCompatibilityDisposition::Native,
            ),
            (
                GitCompatibilityFamily::SparseWorktrees,
                GitCompatibilityDisposition::Native,
            ),
            (
                GitCompatibilityFamily::RebaseStates,
                GitCompatibilityDisposition::Native,
            ),
            (
                GitCompatibilityFamily::AlternateIndexes,
                GitCompatibilityDisposition::Native,
            ),
            (
                GitCompatibilityFamily::Sha256Repositories,
                GitCompatibilityDisposition::RejectBeforeMutation,
            ),
            (
                GitCompatibilityFamily::GuardAndLifecycleHooks,
                GitCompatibilityDisposition::ApprovedHostBoundary,
            ),
            (
                GitCompatibilityFamily::CredentialHelpers,
                GitCompatibilityDisposition::ApprovedHostBoundary,
            ),
            (
                GitCompatibilityFamily::SshAuthentication,
                GitCompatibilityDisposition::Native,
            ),
            (
                GitCompatibilityFamily::BrowserLaunch,
                GitCompatibilityDisposition::ApprovedHostBoundary,
            ),
            (
                GitCompatibilityFamily::EditorLaunch,
                GitCompatibilityDisposition::RawGitBypass,
            ),
            (
                GitCompatibilityFamily::ConfiguredTools,
                GitCompatibilityDisposition::RawGitBypass,
            ),
            (
                GitCompatibilityFamily::ExternalMergeTools,
                GitCompatibilityDisposition::RawGitBypass,
            ),
            (
                GitCompatibilityFamily::CustomGitConfiguration,
                GitCompatibilityDisposition::Native,
            ),
            (
                GitCompatibilityFamily::LargeRepositories,
                GitCompatibilityDisposition::Native,
            ),
        ]);
        assert_eq!(
            dispositions, expected_dispositions,
            "phase 18 profile dispositions must match the accepted compatibility contract"
        );
    }
}
