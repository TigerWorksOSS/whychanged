use std::{fs, process::Command, time::Instant};

use serde_json::{Value, json};

#[test]
fn configured_php_diagnostics_are_bounded_private_and_persisted() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project");
    let bin = temp.path().join("bin");
    let data = temp.path().join("data");
    fs::create_dir(&root).unwrap();
    fs::create_dir(&bin).unwrap();

    // A native fixture exercises direct invocation on Unix and Windows.
    let source = temp.path().join("php_fixture.rs");
    let php = bin.join(format!("php{}", std::env::consts::EXE_SUFFIX));
    fs::write(
        &source,
        r#"
use std::{env, io::{self, Write}, process, thread, time::Duration};

fn main() {
    let args: Vec<_> = env::args().skip(1).collect();
    if args.len() != 1 {
        process::exit(90);
    }
    let secret = env::var("FIXTURE_SECRET").unwrap();
    if args[0] == "--tracked-child" {
        process::exit(23);
    }
    eprintln!("startup warning: {secret}");
    match args[0].as_str() {
        "--version" => println!("PHP 8.4.2 (cli)\nignored {secret}"),
        "-m" => {
            match env::var("FIXTURE_MODE").unwrap().as_str() {
                "fail" => process::exit(7),
                "hang" => thread::sleep(Duration::from_secs(30)),
                "malformed" => {
                    print!("[PHP Modules]\njson\n\x1b[31m{secret}\n[Zend Modules]\n");
                    return;
                }
                _ => {}
            }
            print!("[PHP Modules]\r\njson\r\npdo_mysql\r\n\r\n[Zend Modules]\r\nZend OPcache\r\n");
            if env::var("FIXTURE_MODE").unwrap() == "oversized" {
                io::stdout().write_all(&vec![b'\n'; 4 * 1024 * 1024]).unwrap();
            }
        }
        "--ini" => {
            if env::var("FIXTURE_MODE").unwrap() == "no-ini" {
                print!("Configuration File (php.ini) Path: \nLoaded Configuration File: (none)\nScan for additional .ini files in: (none)\nAdditional .ini files parsed: (none)\n");
            } else {
                print!("Configuration File (php.ini) Path: C:\\{secret}\r\nLoaded Configuration File: C:\\{secret}\\php.ini\r\nScan for additional .ini files in: C:\\{secret}\\conf.d\r\nAdditional .ini files parsed: C:\\{secret}\\20-json.ini,\r\nC:\\{secret}\\30-sql.ini\r\n");
            }
        }
        _ => process::exit(91),
    }
}
"#,
    )
    .unwrap();
    let build = Command::new(std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()))
        .arg(&source)
        .arg("-o")
        .arg(&php)
        .output()
        .unwrap();
    assert!(build.status.success(), "{build:?}");

    let cli = |args: &[&str], mode: &str, runtimes: &str| {
        Command::new(env!("CARGO_BIN_EXE_whychanged"))
            .current_dir(&root)
            .env("WHICHANGED_KEY_BACKEND", "file")
            .env("WHICHANGED_DATA_DIR", &data)
            .env("WHICHANGED_RUNTIMES", runtimes)
            .env("FIXTURE_MODE", mode)
            .env("FIXTURE_SECRET", "should-never-be-reported")
            .env("PATH", &bin)
            .env("PATHEXT", ".EXE")
            .args(args)
            .output()
            .unwrap()
    };
    let doctor = |mode, runtimes| {
        let output = cli(&["doctor", "--json"], mode, runtimes);
        assert!(output.status.success(), "{output:?}");
        assert!(!String::from_utf8_lossy(&output.stdout).contains("should-never-be-reported"));
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };
    assert!(cli(&["init"], "", "").status.success());
    assert!(doctor("", "").get("runtime_diagnostics").is_none());
    assert_eq!(
        doctor("", "php")["relevant_runtimes"]["php"]["version"],
        "PHP 8.4.2 (cli)"
    );

    let config = root.join(".whychanged/runtime-probes.json");
    for invalid in [
        r#"{"probes":["php-modules","php -r"]}"#,
        r#"{"probes":["php-ini"],"args":["-r"]}"#,
        &format!(r#"{{"probes":["php-modules"]}}{}"#, " ".repeat(4096)),
    ] {
        fs::write(&config, invalid).unwrap();
        assert!(doctor("", "").get("runtime_diagnostics").is_none());
    }
    fs::write(
        &config,
        r#"{"probes":["php-version","php-modules","php-ini","php-modules"]}"#,
    )
    .unwrap();
    let available = json!({
        "php-version": {"status": "version", "version": "8.4.2"},
        "php-modules": {"status": "modules", "php": ["json", "pdo_mysql"], "zend": ["Zend OPcache"]},
        "php-ini": {"status": "ini", "loaded": true, "scan_directory": true, "scanned_files": 2}
    });
    assert_eq!(doctor("", "")["runtime_diagnostics"], available);
    assert_eq!(
        doctor("no-ini", "")["runtime_diagnostics"]["php-ini"],
        json!({"status": "ini", "loaded": false, "scan_directory": false, "scanned_files": 0})
    );

    let text = cli(&["doctor"], "", "");
    let text = String::from_utf8(text.stdout).unwrap();
    assert!(text.contains("Zend OPcache"));
    assert!(text.contains("additional files parsed: 2"));
    assert!(!text.contains("should-never-be-reported"));

    for mode in ["fail", "hang", "oversized", "malformed"] {
        let started = Instant::now();
        let report = doctor(mode, "");
        assert!(
            started.elapsed().as_secs() < 10,
            "{mode} exceeded the probe deadline"
        );
        assert_eq!(
            report["runtime_diagnostics"]["php-modules"],
            json!({"status": "incomplete"})
        );
        assert_eq!(
            report["runtime_diagnostics"]["php-ini"], available["php-ini"],
            "INI probe should succeed when the module probe uses mode {mode}"
        );
    }

    let run = cli(
        &["run", "--", php.to_str().unwrap(), "--tracked-child"],
        "fail",
        "",
    );
    assert_eq!(run.status.code(), Some(23), "{run:?}");
    let timeline = cli(&["timeline", "--json"], "", "");
    let timeline: Value = serde_json::from_slice(&timeline.stdout).unwrap();
    let run_id = timeline[0]["execution"]["execution"]["id"]
        .as_i64()
        .unwrap()
        .to_string();
    let show = cli(&["show", &run_id, "--json"], "", "");
    assert!(show.status.success(), "{show:?}");
    assert!(!String::from_utf8_lossy(&show.stdout).contains("should-never-be-reported"));
    let record: Value = serde_json::from_slice(&show.stdout).unwrap();
    assert_eq!(
        record["snapshot"]["state"]["runtime_diagnostics"]["php-modules"],
        json!({"status": "incomplete"})
    );

    fs::remove_file(&php).unwrap();
    for probe in ["php-version", "php-modules", "php-ini"] {
        assert_eq!(
            doctor("", "")["runtime_diagnostics"][probe],
            json!({"status": "unavailable"})
        );
    }
}
