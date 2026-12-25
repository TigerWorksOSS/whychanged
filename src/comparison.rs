use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::snapshot::{PathEntry, PathSnapshot, Runtime, SnapshotState, path_display};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Change {
    pub category: String,
    pub item: String,
    pub before: Option<String>,
    pub after: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<ChangeDetails>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ChangeDetails {
    RuntimeResolution {
        before: Option<Executable>,
        after: Option<Executable>,
    },
    Path {
        before_coverage: PathCoverage,
        after_coverage: PathCoverage,
        added: Vec<PathEntry>,
        removed: Vec<PathEntry>,
        reordered: Vec<PathMove>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Executable {
    pub path: String,
    pub truncated: bool,
    pub path_entry: Option<PathEntry>,
}

impl From<&Runtime> for Executable {
    fn from(runtime: &Runtime) -> Self {
        let (path, truncated) = path_display(&runtime.executable);
        Self {
            path,
            truncated,
            path_entry: runtime.path_entry.clone(),
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PathCoverage {
    Complete,
    Truncated,
    Unavailable,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PathMove {
    pub entry: PathEntry,
    pub previous_position: usize,
}

fn path_changes(before: &SnapshotState, after: &SnapshotState) -> ChangeDetails {
    let coverage = |state: &SnapshotState| match &state.path {
        None => PathCoverage::Unavailable,
        Some(path) if path.truncated => PathCoverage::Truncated,
        Some(_) => PathCoverage::Complete,
    };
    let before_coverage = coverage(before);
    let after_coverage = coverage(after);
    let (mut added, mut removed, mut reordered) = (Vec::new(), Vec::new(), Vec::new());
    if let (
        Some(
            old @ PathSnapshot {
                truncated: false, ..
            },
        ),
        Some(
            new @ PathSnapshot {
                truncated: false, ..
            },
        ),
    ) = (&before.path, &after.path)
    {
        // Pair duplicate entries in occurrence order. Compare the relative
        // ranks of matched entries so insertions and removals aren't moves.
        let mut unmatched: Vec<_> = old.fingerprints.iter().map(Some).collect();
        let mut matched = Vec::new();
        for (index, fingerprint) in new.fingerprints.iter().enumerate() {
            if let Some(previous) = unmatched
                .iter()
                .position(|entry| *entry == Some(fingerprint))
            {
                unmatched[previous] = None;
                matched.push((previous, index));
            } else {
                added.push(new.entries[index].clone());
            }
        }
        let mut old_order: Vec<_> = matched.iter().map(|&(previous, _)| previous).collect();
        old_order.sort_unstable();
        for ((previous, index), old_rank) in matched.into_iter().zip(old_order) {
            if previous != old_rank {
                reordered.push(PathMove {
                    entry: new.entries[index].clone(),
                    previous_position: previous + 1,
                });
            }
        }
        removed.extend(
            old.entries
                .iter()
                .zip(unmatched)
                .filter_map(|(entry, unmatched)| unmatched.map(|_| entry.clone())),
        );
    }
    ChangeDetails::Path {
        before_coverage,
        after_coverage,
        added,
        removed,
        reordered,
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
        let (old, new) = (before.runtimes.get(key), after.runtimes.get(key));
        let location_changed =
            matches!((old, new), (Some(old), Some(new)) if old.executable != new.executable);
        let before_version = old.map(|runtime| runtime.version.clone());
        let after_version = new.map(|runtime| runtime.version.clone());
        if location_changed || before_version != after_version {
            changes.push(Change {
                category: "runtime".into(),
                item: if location_changed {
                    format!("{key} (executable location changed)")
                } else {
                    key.clone()
                },
                before: before_version,
                after: after_version,
                details: Some(ChangeDetails::RuntimeResolution {
                    before: old.map(Executable::from),
                    after: new.map(Executable::from),
                }),
            });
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
        |_, _| Some("fingerprint changed".into()),
    );

    if let Some(change) = changes
        .iter_mut()
        .find(|change| change.category == "environment" && change.item == "PATH")
    {
        change.details = Some(path_changes(before, after));
    }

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
                details: None,
            });
        }
        if old.clean != new.clean || old_status != new_status || content_changed {
            changes.push(Change {
                category: "git".into(),
                item: "working tree".into(),
                before: Some(if old.clean { "clean" } else { "modified" }.into()),
                after: Some(if new.clean { "clean" } else { "modified" }.into()),
                details: None,
            });
        }
    }
    changes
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
                details: None,
            }),
            (Some(_), None) => changes.push(Change {
                category: category.into(),
                item: key.clone(),
                before: Some("present".into()),
                after: None,
                details: None,
            }),
            (Some(old), Some(new)) => {
                if old != new {
                    if let Some(detail) = changed_value(old, new) {
                        changes.push(Change {
                            category: category.into(),
                            item: key.clone(),
                            before: Some("previous".into()),
                            after: Some(detail),
                            details: None,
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
            details: None,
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
            environment: Default::default(),
            path: None,
            files: Default::default(),
            git: None,
        }
    }

    #[test]
    fn legacy_snapshot_keeps_runtime_and_path_fingerprint_comparisons() {
        let mut original = empty();
        original.environment.insert("PATH".into(), "old".into());
        original.runtimes.insert(
            "node".into(),
            Runtime {
                version: "v20".into(),
                executable: "/old/node".into(),
                path_entry: None,
            },
        );
        let serialized = serde_json::to_value(&original).unwrap();
        assert!(serialized.get("path").is_none());
        assert!(serialized["runtimes"]["node"].get("path_entry").is_none());
        let legacy: SnapshotState = serde_json::from_value(serialized).unwrap();
        assert_eq!(legacy, original);
        assert!(compare(&legacy, &original).is_empty());

        let mut current = original;
        current.environment.insert("PATH".into(), "new".into());
        current.path = Some(PathSnapshot {
            entries: vec![],
            fingerprints: vec![],
            truncated: false,
        });
        current.runtimes.get_mut("node").unwrap().executable = "/new/node".into();
        let changes = compare(&legacy, &current);
        assert_eq!(changes.len(), 2);
        assert_eq!(changes[0].item, "node (executable location changed)");
        assert_eq!(changes[0].before, changes[0].after);
        assert!(matches!(
            &changes[1].details,
            Some(ChangeDetails::Path {
                before_coverage: PathCoverage::Unavailable,
                after_coverage: PathCoverage::Complete,
                ..
            })
        ));
    }

    #[test]
    fn detects_runtime_path_version_file_environment_and_git_changes_without_values() {
        let mut old = empty();
        old.runtimes.insert(
            "node".into(),
            Runtime {
                version: "v22".into(),
                executable: "/a/node".into(),
                path_entry: None,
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
                path_entry: None,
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
