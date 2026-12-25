use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::{privacy::environment_fingerprint_format, snapshot::SnapshotState};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Change {
    pub category: String,
    pub item: String,
    pub before: Option<String>,
    pub after: Option<String>,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ComparisonOutcome {
    NoRecordedChanges,
    RecordedChanges,
}

impl ComparisonOutcome {
    pub(crate) fn from_changes(changes: &[Change]) -> Self {
        if changes.is_empty() {
            Self::NoRecordedChanges
        } else {
            Self::RecordedChanges
        }
    }
}

#[derive(Serialize)]
pub(crate) struct ComparisonSummary {
    outcome: ComparisonOutcome,
    input_coverage: &'static str,
}

impl ComparisonSummary {
    pub(crate) fn from_changes(changes: &[Change]) -> Self {
        Self {
            outcome: ComparisonOutcome::from_changes(changes),
            input_coverage: "recorded_inputs_only",
        }
    }
}

pub fn compare(before: &SnapshotState, after: &SnapshotState) -> Vec<Change> {
    let mut changes = Vec::new();
    add_if_changed(
        &mut changes,
        "platform",
        "operating system",
        Some(before.os.clone()),
        Some(after.os.clone()),
    );
    add_if_changed(
        &mut changes,
        "platform",
        "architecture",
        Some(before.architecture.clone()),
        Some(after.architecture.clone()),
    );
    let runtime_keys: BTreeSet<_> = before
        .runtimes
        .keys()
        .chain(after.runtimes.keys())
        .collect();
    for key in runtime_keys {
        match (before.runtimes.get(key), after.runtimes.get(key)) {
            (None, Some(runtime)) => changes.push(Change {
                category: "runtime".into(),
                item: key.clone(),
                before: None,
                after: Some(runtime.version.clone()),
            }),
            (Some(runtime), None) => changes.push(Change {
                category: "runtime".into(),
                item: key.clone(),
                before: Some(runtime.version.clone()),
                after: None,
            }),
            (Some(old), Some(new)) if old != new => {
                changes.push(Change {
                    category: "runtime".into(),
                    item: if old.executable != new.executable {
                        format!("{key} (executable location changed)")
                    } else {
                        key.clone()
                    },
                    before: Some(old.version.clone()),
                    after: Some(new.version.clone()),
                });
            }
            _ => {}
        }
    }
    compare_map(
        "dependency/configuration",
        &before.files,
        &after.files,
        &mut changes,
        |_, _| Some("changed".into()),
    );
    compare_map(
        "environment",
        &before.environment,
        &after.environment,
        &mut changes,
        |old, new| {
            (environment_fingerprint_format(old) == environment_fingerprint_format(new))
                .then(|| "fingerprint changed".into())
        },
    );

    if let (Some(old), Some(new)) = (&before.git, &after.git) {
        add_if_changed(
            &mut changes,
            "git",
            "commit",
            old.commit.clone(),
            new.commit.clone(),
        );
        add_if_changed(
            &mut changes,
            "git",
            "branch",
            old.branch.clone(),
            new.branch.clone(),
        );
        // Legacy fingerprints contain only porcelain status, and incomplete
        // probes can produce different fallback inputs. Compare available
        // content evidence and report incomplete coverage separately.
        let old_status = old
            .working_tree_status_fingerprint
            .as_ref()
            .unwrap_or(&old.working_tree_fingerprint);
        let new_status = new
            .working_tree_status_fingerprint
            .as_ref()
            .unwrap_or(&new.working_tree_fingerprint);
        let content_changed = old
            .working_tree_content_fingerprints
            .iter()
            .any(
                |(path, hash)| match new.working_tree_content_fingerprints.get(path) {
                    Some(new_hash) => new_hash != hash,
                    // Missing evidence indicates a file change only when the
                    // later snapshot has complete coverage. Failed probes are
                    // reported separately.
                    None => new.working_tree_content_complete == Some(true),
                },
            );
        if old
            .working_tree_metadata_fingerprints
            .iter()
            .any(|(path, fingerprint)| {
                new.working_tree_metadata_fingerprints
                    .get(path)
                    .is_some_and(|current| current != fingerprint)
            })
        {
            changes.push(Change {
                category: "git".into(),
                item: "possible working tree change".into(),
                before: None,
                after: Some("file metadata changed while content was unavailable".into()),
            });
        }
        if old.clean != new.clean || old_status != new_status || content_changed {
            changes.push(Change {
                category: "git".into(),
                item: "working tree".into(),
                before: Some(if old.clean { "clean" } else { "modified" }.into()),
                after: Some(if new.clean { "clean" } else { "modified" }.into()),
            });
        }
    }
    changes
}

pub fn environment_fingerprint_formats_differ(
    before: &SnapshotState,
    after: &SnapshotState,
) -> bool {
    before.environment.iter().any(|(name, old)| {
        after.environment.get(name).is_some_and(|new| {
            environment_fingerprint_format(old) != environment_fingerprint_format(new)
        })
    })
}

pub fn git_content_coverage_incomplete(before: &SnapshotState, after: &SnapshotState) -> bool {
    [before, after].iter().any(|snapshot| {
        snapshot
            .git
            .as_ref()
            .and_then(|git| git.working_tree_content_complete)
            == Some(false)
    })
}

fn compare_map<T, F>(
    category: &str,
    before: &std::collections::BTreeMap<String, T>,
    after: &std::collections::BTreeMap<String, T>,
    changes: &mut Vec<Change>,
    mut changed_value: F,
) where
    T: PartialEq,
    F: FnMut(&T, &T) -> Option<String>,
{
    let keys: BTreeSet<_> = before.keys().chain(after.keys()).collect();
    for key in keys {
        match (before.get(key), after.get(key)) {
            (None, Some(_)) => changes.push(Change {
                category: category.into(),
                item: key.clone(),
                before: None,
                after: Some("added".into()),
            }),
            (Some(_), None) => changes.push(Change {
                category: category.into(),
                item: key.clone(),
                before: Some("present".into()),
                after: None,
            }),
            (Some(old), Some(new)) => {
                if old != new {
                    if let Some(detail) = changed_value(old, new) {
                        changes.push(Change {
                            category: category.into(),
                            item: key.clone(),
                            before: Some("previous".into()),
                            after: Some(detail),
                        });
                    }
                }
            }
            (None, None) => unreachable!(),
        }
    }
}

fn add_if_changed(
    changes: &mut Vec<Change>,
    category: &str,
    item: &str,
    before: Option<String>,
    after: Option<String>,
) {
    if before != after {
        changes.push(Change {
            category: category.into(),
            item: item.into(),
            before,
            after,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::snapshot::{GitState, Runtime};

    fn empty() -> SnapshotState {
        SnapshotState {
            os: "macos".into(),
            architecture: "aarch64".into(),
            project_root: "/project".into(),
            working_directory: String::new(),
            runtimes: Default::default(),
            runtime_diagnostics: Default::default(),
            environment: Default::default(),
            files: Default::default(),
            git: None,
        }
    }

    #[test]
    fn detects_runtime_path_version_file_environment_and_git_changes_without_values() {
        let mut old = empty();
        old.runtimes.insert(
            "node".into(),
            Runtime {
                version: "v22".into(),
                executable: "/a/node".into(),
            },
        );
        old.environment
            .insert("PATH".into(), "fingerprint-old-secret-value".into());
        old.environment
            .insert("NODE_ENV".into(), "fingerprint-before".into());
        old.files.insert("pnpm-lock.yaml".into(), "hash-old".into());
        old.git = Some(GitState {
            commit: Some("a".into()),
            branch: Some("main".into()),
            clean: true,
            working_tree_fingerprint: "1".into(),
            working_tree_status_fingerprint: Some("status1".into()),
            working_tree_content_fingerprints: Default::default(),
            working_tree_metadata_fingerprints: Default::default(),
            working_tree_content_complete: Some(true),
        });
        let mut new = old.clone();
        new.runtimes.insert(
            "node".into(),
            Runtime {
                version: "v24".into(),
                executable: "/b/node".into(),
            },
        );
        new.environment.remove("PATH");
        new.environment
            .insert("LANG".into(), "fingerprint-new-secret-value".into());
        new.environment
            .insert("NODE_ENV".into(), "fingerprint-after".into());
        new.files.insert("pnpm-lock.yaml".into(), "hash-new".into());
        new.git.as_mut().unwrap().clean = false;
        new.git.as_mut().unwrap().working_tree_fingerprint = "2".into();
        new.git.as_mut().unwrap().commit = Some("b".into());
        new.git.as_mut().unwrap().branch = Some("feature".into());
        new.architecture = "x86_64".into();
        let changes = compare(&old, &new);
        assert!(
            changes
                .iter()
                .any(|change| change.category == "runtime" && change.item.starts_with("node"))
        );
        assert!(changes.iter().any(|change| change.category == "environment"
            && change.item == "PATH"
            && change.after.is_none()));
        assert!(changes.iter().any(|change| change.category == "environment"
            && change.item == "LANG"
            && change.before.is_none()));
        assert!(changes.iter().any(|change| change.category == "environment"
            && change.item == "NODE_ENV"
            && change.after.as_deref() == Some("fingerprint changed")));
        assert!(
            changes
                .iter()
                .any(|change| change.category == "dependency/configuration"
                    && change.item == "pnpm-lock.yaml")
        );
        assert!(changes.iter().any(|change| change.item == "working tree"));
        assert!(changes.iter().any(|change| change.item == "commit"));
        assert!(changes.iter().any(|change| change.item == "branch"));
        assert!(
            changes
                .iter()
                .any(|change| change.category == "platform" && change.item == "architecture")
        );
        let json = serde_json::to_string(&changes).unwrap();
        assert!(!json.contains("secret-value"));
    }

    #[test]
    fn mixed_environment_formats_preserve_presence_comparisons() {
        let mut before = empty();
        before.environment = [
            ("LANG".into(), "legacy-digest".into()),
            ("LC_CTYPE".into(), "legacy-digest".into()),
        ]
        .into();
        let mut after = empty();
        after.environment = [
            ("LANG".into(), "hmac-sha256-v1:new-digest".into()),
            ("LC_ALL".into(), "hmac-sha256-v1:another-digest".into()),
        ]
        .into();

        assert!(environment_fingerprint_formats_differ(&before, &after));
        assert!(environment_fingerprint_formats_differ(&after, &before));
        assert!(!environment_fingerprint_formats_differ(&before, &before));
        assert!(!environment_fingerprint_formats_differ(&after, &after));
        let changes = compare(&before, &after);
        assert_eq!(changes.len(), 2);
        assert_eq!(changes[0].item, "LC_ALL");
        assert!(changes[0].before.is_none());
        assert_eq!(changes[1].item, "LC_CTYPE");
        assert!(changes[1].after.is_none());
    }

    #[test]
    fn identical_environment_and_configuration_fingerprints_are_not_changes() {
        let mut before = empty();
        before
            .environment
            .insert("LANG".into(), "same-environment-fingerprint".into());
        before
            .environment
            .insert("PATH".into(), "same-path-fingerprint".into());
        before
            .files
            .insert("Cargo.toml".into(), "same-manifest-fingerprint".into());
        before
            .files
            .insert("Cargo.lock".into(), "same-lock-fingerprint".into());

        assert!(compare(&before, &before.clone()).is_empty());
    }

    #[test]
    fn changed_git_content_coverage_is_reported_and_legacy_snapshots_remain_compatible() {
        let mut before = empty();
        before.git = Some(GitState {
            commit: Some("commit".into()),
            branch: Some("main".into()),
            clean: false,
            working_tree_fingerprint: "same".into(),
            working_tree_status_fingerprint: None,
            working_tree_content_fingerprints: Default::default(),
            working_tree_metadata_fingerprints: Default::default(),
            working_tree_content_complete: Some(false),
        });
        assert!(compare(&before, &before).is_empty());
        assert!(git_content_coverage_incomplete(&before, &before));

        let mut after = before.clone();
        after.git.as_mut().unwrap().working_tree_content_complete = Some(true);
        let changes = compare(&before, &after);
        assert!(changes.is_empty());

        let legacy_git: GitState = serde_json::from_str(
            r#"{"commit":"commit","branch":"main","clean":false,"working_tree_fingerprint":"same"}"#,
        )
        .unwrap();
        assert_eq!(legacy_git.working_tree_content_complete, None);
        let mut legacy = after;
        legacy.git = Some(legacy_git);
        assert!(compare(&before, &legacy).is_empty());
    }

    #[test]
    fn dirty_to_deleted_status_and_other_file_content_edits_are_compared() {
        let mut before = empty();
        before.git = Some(GitState {
            commit: Some("c".into()),
            branch: Some("main".into()),
            clean: false,
            working_tree_fingerprint: "combined-old".into(),
            working_tree_status_fingerprint: Some("status-dirty-a".into()),
            working_tree_content_fingerprints: [
                ("a.txt".into(), "a1".into()),
                ("b.txt".into(), "b1".into()),
            ]
            .into(),
            working_tree_metadata_fingerprints: Default::default(),
            working_tree_content_complete: Some(false),
        });
        let mut after = before.clone();
        let git = after.git.as_mut().unwrap();
        git.working_tree_status_fingerprint = Some("status-dirty-b-deletion".into());
        git.working_tree_content_fingerprints
            .insert("b.txt".into(), "b2".into());
        let changes = compare(&before, &after);
        assert_eq!(
            changes
                .iter()
                .filter(|change| change.item == "working tree")
                .count(),
            1
        );
        // Coverage-only transitions remain quiet.
        let mut coverage = before.clone();
        coverage.git.as_mut().unwrap().working_tree_content_complete = Some(true);
        assert!(compare(&before, &coverage).is_empty());
    }

    #[test]
    fn missing_prior_content_path_reports_change_or_coverage_loss() {
        let mut before = empty();
        before.git = Some(GitState {
            commit: Some("c".into()),
            branch: Some("main".into()),
            clean: false,
            working_tree_fingerprint: "combined".into(),
            working_tree_status_fingerprint: Some("status".into()),
            working_tree_content_fingerprints: [("path-hash".into(), "content-hash".into())].into(),
            working_tree_metadata_fingerprints: Default::default(),
            working_tree_content_complete: Some(true),
        });
        let mut after = before.clone();
        after
            .git
            .as_mut()
            .unwrap()
            .working_tree_content_fingerprints
            .clear();
        assert!(
            compare(&before, &after)
                .iter()
                .any(|change| change.item == "working tree")
        );
        after.git.as_mut().unwrap().working_tree_content_complete = Some(false);
        assert!(compare(&before, &after).is_empty());
        assert!(git_content_coverage_incomplete(&before, &after));
        assert!(git_content_coverage_incomplete(&after, &before));
        before.git.as_mut().unwrap().working_tree_content_complete = Some(false);
        assert!(compare(&before, &after).is_empty());
        assert!(git_content_coverage_incomplete(&before, &after));
    }
}
