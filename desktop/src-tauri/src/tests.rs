use super::*;
use std::fs;

#[test]
fn missing_or_incompatible_database_is_not_created_or_migrated() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("whychanged.sqlite3");
    assert_eq!(read(&path, None, None, None).unwrap()["missing"], true);
    assert!(!path.exists());
    for version in [3, 99] {
        Connection::open(&path)
            .unwrap()
            .pragma_update(None, "user_version", version)
            .unwrap();
        let original = fs::read(&path).unwrap();
        assert!(
            read(&path, None, None, None)
                .unwrap_err()
                .contains("unsupported")
        );
        assert_eq!(fs::read(&path).unwrap(), original);
    }
}

#[test]
fn reads_cli_history_without_disclosing_private_fields() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("whychanged.sqlite3");
    let db = Connection::open(&path).unwrap();
    db.execute_batch("PRAGMA user_version=5;
    CREATE TABLE projects(project_id TEXT PRIMARY KEY,root_path TEXT);
    INSERT INTO projects VALUES ('private','atlas'),('other','empty');
    CREATE TABLE snapshots(id INTEGER PRIMARY KEY,project_id TEXT,payload TEXT);
    CREATE TABLE executions(id INTEGER PRIMARY KEY,project_id TEXT,command_key TEXT,command_label TEXT,cwd_key TEXT,snapshot_id INTEGER,exit_code INTEGER, started_at INTEGER,duration_ms INTEGER);
    INSERT INTO executions VALUES (1,'private','private','npm','a',1,0,1,18),
    (2,'private','private','npm','b',1,0,2,18),
    (3,'private','private','npm','a',2,1,3,11);").unwrap();
    for i in 1..=2 {
        let s = json!({"os":"test","architecture":"arm","project_root":"atlas","working_directory":".","runtimes":{},"environment":{"NODE_ENV":format!("private{i}")},"files":{"package.json":format!("private{i}")},"git":null});
        db.execute(
            "INSERT INTO snapshots VALUES (?1,'private',?2)",
            (i, s.to_string()),
        )
        .unwrap();
    }
    drop(db);
    let original = fs::read(&path).unwrap();
    let d = read(&path, None, None, None).unwrap();
    assert_eq!(d["runs"][0]["baseline"], 1);
    assert_eq!(d["runs"].as_array().unwrap().len(), 3);
    assert!(!d.to_string().contains("\"private\""));
    assert_eq!(read(&path, Some(2), None, None).unwrap()["runs"], json!([]));
    assert!(read(&path, Some(2), Some(3), None).is_err());
    let detail = read(&path, Some(1), Some(3), Some(1)).unwrap();
    assert_eq!(detail["changes"].as_array().unwrap().len(), 2);
    assert!(!detail.to_string().contains("private"));
    assert_eq!(fs::read(&path).unwrap(), original);
}

#[test]
fn corrupt_data_does_not_leak_into_errors() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("whychanged.sqlite3");
    fs::write(&path, "private data").unwrap();
    assert!(
        !read(&path, None, None, None)
            .unwrap_err()
            .contains("private")
    );
}
