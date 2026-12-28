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
    assert_eq!(hist["db_path"], serde_json::Value::Null);
    assert_eq!(hist["runs"][0]["ip"], serde_json::Value::Null);
    assert_eq!(hist["runs"][0]["vpn"], serde_json::Value::Null);
    assert_eq!(hist["runs"][0]["server"], serde_json::Value::Null);
    assert_eq!(hist["runs"][0]["isp"], serde_json::Value::Null);
    assert_eq!(hist["runs"][0]["iface"], "Wi-Fi");

    let out = command()
        .args(["--history", "--no-unicode", "--no-color", "--db"])
        .arg(&db_path)
        .output()
        .unwrap();
    assert!(out.status.success());
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.is_ascii(), "expected pure ASCII output, got: {text}");

    // Verify --export (JSON privacy ON) and --history --md
    let json_export = dir.path().join("out.json");
    let out = command()
        .args(["--export"])
        .arg(&json_export)
        .args(["--privacy", "--db"])
        .arg(&db_path)
        .output()
        .unwrap();
    assert!(out.status.success());
    let exported: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&json_export).unwrap()).unwrap();
    assert_eq!(exported["count"], 1);
    assert_eq!(exported["privacy_mode"], true);
    assert_eq!(exported["results"][0]["ip"], serde_json::Value::Null);

    let out = command()
        .args(["--history", "0", "--md", "--privacy", "--db"])
        .arg(&db_path)
        .output()
        .unwrap();
    assert!(out.status.success());
    let md_text = String::from_utf8_lossy(&out.stdout);
    assert!(md_text.contains("# `blip` Speed Test Export"));
    assert!(md_text.contains("`******`"));

    let blip_home = dir.path().join("blip_home");
    std::fs::create_dir_all(&blip_home).unwrap();

    // Uncached offline --list-servers returns only built-in Cloudflare Anycast
    let out = command()
        .env("BLIP_HOME", &blip_home)
        .args(["--list-servers", "--offline", "--json"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let uncached: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(uncached["count"].as_u64().unwrap(), 1);
    assert_eq!(uncached["servers"][0]["id"], "cloudflare");

    // Seed signed verified registry into isolated BLIP_HOME and query --country DE
    std::fs::write(
        blip_home.join("verified_servers.json"),
        include_bytes!("../docs/registry/servers.json"),
    )
    .unwrap();
    std::fs::write(
        blip_home.join("verified_servers.json.sig"),
        include_bytes!("../docs/registry/servers.json.sig"),
    )
    .unwrap();
    let out = command()
        .env("BLIP_HOME", &blip_home)
        .args(["--list-servers", "--offline", "--country", "DE", "--json"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let srvs: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(srvs["count"].as_u64().unwrap() >= 1);

    let out = command().arg("--install-desktop").output().unwrap();
    assert!(out.status.success());

    let out = command()
        .args(["--server", "no-such-server-xyz", "--cli", "--offline"])
        .output()
        .unwrap();
    assert!(!out.status.success());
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
            .env("BLIP_UPDATE_FAKE_CHANNEL", "standalone")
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
