use rusqlite::Connection;
use tempfile::TempDir;

#[test]
fn test_cli_subprocess_modes() {
    let exe = env!("CARGO_BIN_EXE_blip");
    let dir = TempDir::new().unwrap();
    let db_path = dir.path().join("cli_test.db");
    let command = || {
        let mut cmd = std::process::Command::new(exe);
        cmd.env("BLIP_CONFIG", dir.path().join("missing.json"))
            .env("BLIP_HOME", dir.path());
        cmd
    };

    {
        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "CREATE TABLE results (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                tested_at TEXT NOT NULL,
                ping_ms REAL NOT NULL,
                download_mbps REAL NOT NULL,
                upload_mbps REAL NOT NULL,
                isp TEXT DEFAULT 'Unknown',
                location TEXT DEFAULT 'Unknown',
                ip TEXT DEFAULT '',
                iface TEXT DEFAULT 'Unknown',
                vpn TEXT DEFAULT '',
                down_mb REAL DEFAULT 25.0,
                up_mb REAL DEFAULT 10.0,
                edge TEXT DEFAULT '--'
            );
            INSERT INTO results (tested_at, ping_ms, download_mbps, upload_mbps, isp, location, ip, iface, vpn, down_mb, up_mb, edge)
            VALUES ('2026-12-15 12:00', 15.0, 100.0, 50.0, 'AcmeISP', 'City, CC', '198.51.100.1', 'Wi-Fi (en0)', 'wg0', 25.0, 10.0, 'BLR (Bengaluru, IN)');",
        )
        .unwrap();
    }

    let out = command().arg("--version").output().unwrap();
    assert!(out.status.success());
    let ver = String::from_utf8_lossy(&out.stdout);
    assert!(ver.contains("blip"));

    let out = command()
        .args(["--doctor", "--offline", "--json", "--db"])
        .arg(&db_path)
        .output()
        .unwrap();
    assert!(out.status.success());
    let doc: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(doc["ok"], true);

    let out = command()
        .args(["--history", "0", "--json", "--privacy", "--db"])
        .arg(&db_path)
        .output()
        .unwrap();
    assert!(out.status.success());
    let hist: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(hist["ok"], true);
    assert_eq!(hist["total_runs"], 1);
    assert_eq!(hist["privacy_mode"], true);
    assert_eq!(hist["runs"][0]["ip"], "░░░.░░░.░░░.░░░");
    assert_eq!(hist["runs"][0]["vpn"], "░░░");

    let out = command()
        .args(["--history", "--no-unicode", "--no-color", "--db"])
        .arg(&db_path)
        .output()
        .unwrap();
    assert!(out.status.success());
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.is_ascii(), "expected pure ASCII output, got: {text}");
}

#[cfg(windows)]
#[test]
fn windows_bom_config_and_paths() {
    let dir = TempDir::new().unwrap();
    let root = dir.path().join("带 空格");
    std::fs::create_dir_all(&root).unwrap();
    let config = root.join("配置.json");
    std::fs::write(&config, "\u{feff}{\"privacy\":true}").unwrap();
    let run = |args: &[&str]| {
        std::process::Command::new(env!("CARGO_BIN_EXE_blip"))
            .env("BLIP_CONFIG", &config)
            .env("BLIP_HOME", &root)
            .env("BLIP_UPDATE_FAKE_LATEST", "v1.0.0")
            .args(args)
            .output()
            .unwrap()
    };
    let out = run(&["--history", "--json"]);
    assert!(out.status.success());
    assert!(out.stderr.is_empty());
    let value: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(value["privacy_mode"], true);
    assert!(root.join("history.db").is_file());
    let out = run(&["--history", "--json", "--db", root.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(1));
    let value: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(value["ok"], false);
    let info = run(&["--check-update", "--json"]);
    let value: serde_json::Value = serde_json::from_slice(&info.stdout).unwrap();
    assert!(value["upgrade_command"]
        .as_str()
        .unwrap()
        .starts_with("explorer.exe https://"));
    assert_eq!(run(&["--privacy"]).status.code(), Some(2));
}
