use std::{cmp::Ordering, collections::BTreeMap};

use serde::{Deserialize, Serialize};

use crate::{
    privacy::environment_fingerprint_format,
    snapshot::{PathEntry, PathSnapshot, Runtime, SnapshotState, path_display},
};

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

fn executable_changed(
    old: &Runtime,
    before: &SnapshotState,
    new: &Runtime,
    after: &SnapshotState,
) -> bool {
    use std::path::Path;

    if let (Some(old_id), Some(new_id)) = (&old.executable_fingerprint, &new.executable_fingerprint)
    {
        return old_id != new_id;
    }

    // Older records use relative paths for relative PATH components.
    let location = |runtime: &Runtime, state: &SnapshotState| {
        let path = Path::new(&runtime.executable);
        if path.is_absolute() {
            path.to_path_buf()
        } else {
            Path::new(&state.project_root)
                .join(&state.working_directory)
                .join(path)
        }
    };
    location(old, before) != location(new, after)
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
    compare_with_text(before, after, |_, english, args| match args {
        [("runtime", value)] => english.replace("{runtime}", value),
        _ => english.to_owned(),
    })
}

pub(crate) fn compare_with_text(
    before: &SnapshotState,
    after: &SnapshotState,
    text: impl Fn(&str, &str, &[(&str, &str)]) -> String,
) -> Vec<Change> {
    let label = |key: &str, english: &str| text(key, english, &[]);
    let mut changes = Vec::new();
    add_if_changed(
        &mut changes,
        "platform",
        || label("change_operating_system", "operating system"),
        Some(before.os.as_str()),
        Some(after.os.as_str()),
    );
    add_if_changed(
        &mut changes,
        "platform",
        || label("change_architecture", "architecture"),
        Some(before.architecture.as_str()),
        Some(after.architecture.as_str()),
    );
    merge_btree_maps(&before.runtimes, &after.runtimes, |key, old, new| {
        let location_changed = matches!((old, new), (Some(old), Some(new)) if executable_changed(old, before, new, after));
        let before_version = old.map(|runtime| runtime.version.as_str());
        let after_version = new.map(|runtime| runtime.version.as_str());
        if location_changed || before_version != after_version {
            changes.push(Change {
                category: "runtime".into(),
                item: if location_changed {
                    text(
                        "change_executable",
                        "{runtime} (executable location changed)",
                        &[("runtime", key)],
                    )
                } else {
                    key.clone()
                },
                before: before_version.map(str::to_owned),
                after: after_version.map(str::to_owned),
                details: Some(ChangeDetails::RuntimeResolution {
                    before: old.map(Executable::from),
                    after: new.map(Executable::from),
                }),
            });
        }
    });
    compare_map(
        "dependency/configuration",
        &before.files,
        &after.files,
        &mut changes,
        label,
        |_, _| Some(label("change_changed", "changed")),
    );
    compare_map(
        "environment",
        &before.environment,
        &after.environment,
        &mut changes,
        label,
        |old, new| {
            (environment_fingerprint_format(old) == environment_fingerprint_format(new))
                .then(|| label("change_fingerprint_changed", "fingerprint changed"))
        },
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
            || label("change_commit", "commit"),
            old.commit.as_deref(),
            new.commit.as_deref(),
        );
        add_if_changed(
            &mut changes,
            "git",
            || label("change_branch", "branch"),
            old.branch.as_deref(),
            new.branch.as_deref(),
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
                item: label(
                    "change_possible_working_tree_change",
                    "possible working tree change",
                ),
                before: None,
                after: Some(label(
                    "change_file_metadata_changed_while_content_was_unavailable",
                    "file metadata changed while content was unavailable",
                )),
                details: None,
            });
        }
        if old.clean != new.clean || old_status != new_status || content_changed {
            changes.push(Change {
                category: "git".into(),
                item: label("change_working_tree", "working tree"),
                before: Some(if old.clean {
                    label("clean", "clean")
                } else {
                    label("modified", "modified")
                }),
                after: Some(if new.clean {
                    label("clean", "clean")
                } else {
                    label("modified", "modified")
                }),
                details: None,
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

fn merge_btree_maps<K, V>(
    before: &BTreeMap<K, V>,
    after: &BTreeMap<K, V>,
    mut visit: impl FnMut(&K, Option<&V>, Option<&V>),
) where
    K: Ord,
{
    let mut left = before.iter().peekable();
    let mut right = after.iter().peekable();
    loop {
        match (left.peek(), right.peek()) {
            (Some(&(lk, _)), Some(&(rk, _))) => match lk.cmp(rk) {
                Ordering::Less => {
                    let (k, lv) = left.next().unwrap();
                    visit(k, Some(lv), None);
                }
                Ordering::Greater => {
                    let (k, rv) = right.next().unwrap();
                    visit(k, None, Some(rv));
                }
                Ordering::Equal => {
                    let (k, lv) = left.next().unwrap();
                    let (_, rv) = right.next().unwrap();
                    visit(k, Some(lv), Some(rv));
                }
            },
            (Some(_), None) => {
                for (k, lv) in left {
                    visit(k, Some(lv), None);
                }
                break;
            }
            (None, Some(_)) => {
                for (k, rv) in right {
                    visit(k, None, Some(rv));
                }
                break;
            }
            (None, None) => break,
        }
    }
}

fn compare_map<T, F>(
    category: &str,
    before: &BTreeMap<String, T>,
    after: &BTreeMap<String, T>,
    changes: &mut Vec<Change>,
    label: impl Fn(&str, &str) -> String,
    mut changed_value: F,
) where
    T: PartialEq,
    F: FnMut(&T, &T) -> Option<String>,
{
    merge_btree_maps(before, after, |key, old, new| match (old, new) {
        (None, Some(_)) => changes.push(Change {
            category: category.into(),
            item: key.clone(),
            before: None,
            after: Some(label("change_added", "added")),
            details: None,
        }),
        (Some(_), None) => changes.push(Change {
            category: category.into(),
            item: key.clone(),
            before: Some(label("change_present", "present")),
            after: None,
            details: None,
        }),
        (Some(old), Some(new)) => {
            if old != new {
                if let Some(detail) = changed_value(old, new) {
                    changes.push(Change {
                        category: category.into(),
                        item: key.clone(),
                        before: Some(label("change_previous", "previous")),
                        after: Some(detail),
                        details: None,
                    });
                }
            }
        }
        (None, None) => unreachable!(),
    });
}

fn add_if_changed(
    changes: &mut Vec<Change>,
    category: &str,
    item: impl FnOnce() -> String,
    before: Option<&str>,
    after: Option<&str>,
) {
    if before != after {
        changes.push(Change {
            category: category.into(),
            item: item(),
            before: before.map(str::to_owned),
            after: after.map(str::to_owned),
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
            runtime_diagnostics: Default::default(),
            environment: Default::default(),
            path: None,
            files: Default::default(),
            git: None,
        }
    }

    #[cfg(unix)]
    #[test]
    fn executable_identity_matches_legacy_relative_paths_and_distinguishes_native_bytes() {
        use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
        let state = empty();
        let legacy = Runtime {
            version: "v20".into(),
            executable: "node".into(),
            executable_fingerprint: None,
            path_entry: None,
        };
        let mut current = legacy.clone();
        current.executable = "/project/node".into();
        current.executable_fingerprint =
            Some(crate::privacy::fingerprint(&[0; 32], b"/project/node"));
        assert!(!executable_changed(&legacy, &state, &current, &state));
        let mut dotted = legacy;
        dotted.executable = "./node".into();
        assert!(!executable_changed(&dotted, &state, &current, &state));

        let runtime = |bytes| Runtime {
            executable: OsStr::from_bytes(bytes).to_string_lossy().into_owned(),
            executable_fingerprint: Some(crate::privacy::fingerprint(&[0; 32], bytes)),
            ..current.clone()
        };
        let first = runtime(b"/opt/\xff/node");
        let second = runtime(b"/opt/\xfe/node");
        assert_eq!(first.executable, second.executable);
        assert!(executable_changed(&first, &state, &second, &state));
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
                executable_fingerprint: None,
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
                executable_fingerprint: None,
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
                executable_fingerprint: None,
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
