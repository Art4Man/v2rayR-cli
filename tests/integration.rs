use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

static TEST_COUNTER: AtomicU32 = AtomicU32::new(0);

/// Helper: build and get the binary path
fn binary_path() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_BIN_EXE_v2rayr"))
}

/// Create a unique temp directory per test to avoid interference
fn create_test_home() -> String {
    let id = TEST_COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("v2rayr-test-{}-{}", std::process::id(), id));
    std::fs::create_dir_all(&dir).unwrap();
    dir.to_string_lossy().to_string()
}

fn cleanup(home: &str) {
    let _ = std::fs::remove_dir_all(home);
}

/// Helper: run the v2rayr binary with args using a specific HOME
fn run_with_home(home: &str, args: &[&str]) -> std::process::Output {
    let xdg_config_home = format!("{home}/.config");
    let appdata = format!("{home}/AppData/Roaming");
    let localappdata = format!("{home}/AppData/Local");
    let config_dir = format!("{home}/v2rayr-cli-config");

    Command::new(binary_path())
        .args(args)
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", &xdg_config_home)
        .env("APPDATA", &appdata)
        .env("LOCALAPPDATA", &localappdata)
        .env("V2RAYR_CONFIG_DIR", &config_dir)
        .output()
        .expect("Failed to execute binary")
}

// --- CLI Integration Tests ---

#[test]
fn test_help_output() {
    let output = Command::new(binary_path())
        .args(["--help"])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success());
    assert!(stdout.contains("v2rayr"));
    assert!(stdout.contains("server"));
    assert!(stdout.contains("tui"));
}

#[test]
fn test_server_list_empty() {
    let home = create_test_home();
    let output = run_with_home(&home, &["server", "list"]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success());
    assert!(
        stdout.contains("No servers found"),
        "Expected 'No servers found', got: {}",
        stdout
    );
    cleanup(&home);
}

#[test]
fn test_config_show_defaults() {
    let home = create_test_home();
    let output = run_with_home(&home, &["config", "show"]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success());
    assert!(
        stdout.contains("socks_port"),
        "missing socks_port: {}",
        stdout
    );
    assert!(stdout.contains("10808"), "missing 10808: {}", stdout);
    assert!(
        stdout.contains("http_port"),
        "missing http_port: {}",
        stdout
    );
    assert!(stdout.contains("10809"), "missing 10809: {}", stdout);
    cleanup(&home);
}

#[test]
fn test_config_path() {
    let home = create_test_home();
    let output = run_with_home(&home, &["config", "path"]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success());
    assert!(stdout.contains("v2rayr-cli"), "got: {}", stdout);
    cleanup(&home);
}

#[test]
fn test_status_disconnected() {
    let home = create_test_home();
    let output = run_with_home(&home, &["status"]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success());
    assert!(stdout.contains("Disconnected"));
    cleanup(&home);
}

#[test]
fn test_disconnect_when_not_connected() {
    let home = create_test_home();
    let output = run_with_home(&home, &["disconnect"]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success());
    assert!(stdout.contains("Not connected"), "got: {}", stdout);
    cleanup(&home);
}

#[test]
fn test_import_vmess_link() {
    let home = create_test_home();
    let vmess_link = "vmess://eyJhZGQiOiIxOTIuMTY4LjEuMSIsInBvcnQiOiI0NDMiLCJpZCI6ImExYjJjM2Q0LWU1ZjYtNzg5MC1hYmNkLWVmMDEyMzQ1Njc4OSIsImFpZCI6IjAiLCJzY3kiOiJhdXRvIiwibmV0Ijoid3MiLCJ0eXBlIjoibm9uZSIsImhvc3QiOiIiLCJwYXRoIjoiL3BhdGgiLCJ0bHMiOiJ0bHMiLCJzbmkiOiJleGFtcGxlLmNvbSIsImFscG4iOiIiLCJmcCI6IiIsInBzIjoiVGVzdCBTZXJ2ZXIiLCJ2IjoiMiJ9";

    let output = run_with_home(&home, &["import", vmess_link]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "import failed: {}", stdout);
    assert!(stdout.contains("Imported: 1"), "got: {}", stdout);

    // Verify it shows in server list
    let list_output = run_with_home(&home, &["server", "list", "--output", "json"]);
    let list_stdout = String::from_utf8_lossy(&list_output.stdout);
    assert!(
        list_stdout.contains("192.168.1.1"),
        "json list: {}",
        list_stdout
    );
    assert!(
        list_stdout.contains("Test Server"),
        "json list: {}",
        list_stdout
    );

    cleanup(&home);
}

#[test]
fn test_import_vless_link() {
    let home = create_test_home();
    let vless_link = "vless://a1b2c3d4-e5f6-7890-abcd-ef0123456789@example.com:443?security=tls&type=ws&path=%2Fws&sni=example.com#Test%20VLESS";

    let output = run_with_home(&home, &["import", vless_link]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success());
    assert!(stdout.contains("Imported: 1"), "got: {}", stdout);

    cleanup(&home);
}

#[test]
fn test_import_ss_link() {
    let home = create_test_home();
    let ss_link = "ss://YWVzLTI1Ni1nY206cGFzc3dvcmQ@192.168.1.1:8388#Test%20SS";

    let output = run_with_home(&home, &["import", ss_link]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success());
    assert!(stdout.contains("Imported: 1"), "got: {}", stdout);

    cleanup(&home);
}

#[test]
fn test_import_trojan_link() {
    let home = create_test_home();
    let trojan_link =
        "trojan://password123@example.com:443?security=tls&sni=example.com#Test%20Trojan";

    let output = run_with_home(&home, &["import", trojan_link]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success());
    assert!(stdout.contains("Imported: 1"), "got: {}", stdout);

    cleanup(&home);
}

#[test]
fn test_import_invalid_link() {
    let home = create_test_home();
    let output = run_with_home(&home, &["import", "invalid://notavalidlink"]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success());
    assert!(
        stdout.contains("Errors: 1") || stderr.contains("Unrecognized"),
        "stdout: {}\nstderr: {}",
        stdout,
        stderr
    );
    cleanup(&home);
}

#[test]
fn test_import_and_export_roundtrip() {
    let home = create_test_home();
    let vless_link = "vless://a1b2c3d4-e5f6-7890-abcd-ef0123456789@example.com:443?security=tls&type=ws&path=%2Fws&sni=example.com#Roundtrip%20Test";

    let import_output = run_with_home(&home, &["import", vless_link]);
    assert!(import_output.status.success());

    let export_output = run_with_home(&home, &["export", "--all"]);
    let export_stdout = String::from_utf8_lossy(&export_output.stdout);
    assert!(export_output.status.success());
    assert!(export_stdout.contains("vless://"), "got: {}", export_stdout);
    assert!(
        export_stdout.contains("example.com"),
        "got: {}",
        export_stdout
    );

    cleanup(&home);
}

#[test]
fn test_server_add_and_remove() {
    let home = create_test_home();

    let add_output = run_with_home(
        &home,
        &[
            "server",
            "add",
            "vmess",
            "--address",
            "10.0.0.1",
            "--port",
            "443",
            "--password",
            "test-uuid-1234",
            "--remarks",
            "CLI Test Server",
        ],
    );
    assert!(add_output.status.success());

    let list_output = run_with_home(&home, &["server", "list", "--output", "plain"]);
    let list_stdout = String::from_utf8_lossy(&list_output.stdout);
    assert!(
        list_stdout.contains("CLI Test Server"),
        "got: {}",
        list_stdout
    );

    // Get the server ID from JSON output
    let json_output = run_with_home(&home, &["server", "list", "--output", "json"]);
    let json_stdout = String::from_utf8_lossy(&json_output.stdout);
    let servers: Vec<serde_json::Value> = serde_json::from_str(&json_stdout).unwrap();
    let id = servers[0]["id"].as_str().unwrap();

    let rm_output = run_with_home(&home, &["server", "rm", id]);
    assert!(rm_output.status.success());

    let list_output2 = run_with_home(&home, &["server", "list"]);
    let list_stdout2 = String::from_utf8_lossy(&list_output2.stdout);
    assert!(
        list_stdout2.contains("No servers found"),
        "got: {}",
        list_stdout2
    );

    cleanup(&home);
}

#[test]
fn test_config_set_and_reset() {
    let home = create_test_home();

    let set_output = run_with_home(&home, &["config", "set", "inbound.socks_port", "1080"]);
    assert!(set_output.status.success());

    let show_output = run_with_home(&home, &["config", "show"]);
    let show_stdout = String::from_utf8_lossy(&show_output.stdout);
    assert!(show_stdout.contains("1080"), "got: {}", show_stdout);

    let reset_output = run_with_home(&home, &["config", "reset"]);
    assert!(reset_output.status.success());

    let show_output2 = run_with_home(&home, &["config", "show"]);
    let show_stdout2 = String::from_utf8_lossy(&show_output2.stdout);
    assert!(show_stdout2.contains("10808"), "got: {}", show_stdout2);

    cleanup(&home);
}

#[test]
fn test_routing_list() {
    let home = create_test_home();
    let output = run_with_home(&home, &["routing", "list"]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success());
    assert!(
        stdout.contains("Bypass China") || stdout.contains("default-bypass-cn"),
        "got: {}",
        stdout
    );
    cleanup(&home);
}

#[test]
fn test_routing_show() {
    let home = create_test_home();
    let output = run_with_home(&home, &["routing", "show"]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success());
    assert!(
        stdout.contains("Bypass China") || stdout.contains("direct"),
        "got: {}",
        stdout
    );
    cleanup(&home);
}

#[test]
fn test_routing_set() {
    let home = create_test_home();
    let output = run_with_home(&home, &["routing", "set", "default-global"]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success());
    assert!(stdout.contains("Global Proxy"), "got: {}", stdout);
    cleanup(&home);
}

#[test]
fn test_speed_ping_no_servers() {
    let home = create_test_home();
    let output = run_with_home(&home, &["speed", "ping"]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success());
    assert!(stdout.contains("No servers to ping"), "got: {}", stdout);
    cleanup(&home);
}

#[test]
fn test_connect_no_server() {
    let home = create_test_home();
    let output = run_with_home(&home, &["connect"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success() || stderr.contains("No server"),
        "stderr: {}",
        stderr
    );
    cleanup(&home);
}

#[test]
fn test_export_empty() {
    let home = create_test_home();
    let output = run_with_home(&home, &["export", "--all"]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success());
    assert!(stdout.contains("No servers to export"), "got: {}", stdout);
    cleanup(&home);
}

#[test]
fn test_import_multiple_links() {
    let home = create_test_home();
    let vmess_link = "vmess://eyJhZGQiOiIxOTIuMTY4LjEuMSIsInBvcnQiOiI0NDMiLCJpZCI6ImExYjJjM2Q0LWU1ZjYtNzg5MC1hYmNkLWVmMDEyMzQ1Njc4OSIsImFpZCI6IjAiLCJzY3kiOiJhdXRvIiwibmV0Ijoid3MiLCJ0eXBlIjoibm9uZSIsImhvc3QiOiIiLCJwYXRoIjoiL3BhdGgiLCJ0bHMiOiJ0bHMiLCJzbmkiOiJleGFtcGxlLmNvbSIsImFscG4iOiIiLCJmcCI6IiIsInBzIjoiVGVzdCBWTWVzcyIsInYiOiIyIn0=";
    let trojan_link =
        "trojan://password123@example.com:443?security=tls&sni=example.com#Test%20Trojan";

    let output = run_with_home(&home, &["import", vmess_link, trojan_link]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success());
    assert!(stdout.contains("Imported: 2"), "got: {}", stdout);

    // Should have 2 servers
    let list = run_with_home(&home, &["server", "list", "--output", "json"]);
    let list_stdout = String::from_utf8_lossy(&list.stdout);
    let servers: Vec<serde_json::Value> = serde_json::from_str(&list_stdout).unwrap();
    assert_eq!(
        servers.len(),
        2,
        "expected 2 servers, got {}",
        servers.len()
    );

    cleanup(&home);
}

#[test]
fn test_routing_rule_add_and_remove() {
    let home = create_test_home();

    // Initialize routing rulesets by listing first
    run_with_home(&home, &["routing", "list"]);

    // Add a rule
    let add_output = run_with_home(
        &home,
        &[
            "routing",
            "rule-add",
            "--outbound",
            "block",
            "--domain",
            "geosite:category-ads-all",
        ],
    );
    let add_stdout = String::from_utf8_lossy(&add_output.stdout);
    assert!(add_output.status.success(), "got: {}", add_stdout);
    assert!(add_stdout.contains("Rule added"), "got: {}", add_stdout);

    // Show should contain the new rule
    let show = run_with_home(&home, &["routing", "show", "--output", "json"]);
    let show_stdout = String::from_utf8_lossy(&show.stdout);
    assert!(
        show_stdout.contains("category-ads-all"),
        "got: {}",
        show_stdout
    );

    // Remove the last rule (index should be the count - 1)
    let show_data: serde_json::Value = serde_json::from_str(&show_stdout).unwrap();
    let rules = show_data["rules"].as_array().unwrap();
    let last_idx = rules.len() - 1;

    let rm_output = run_with_home(&home, &["routing", "rule-rm", &last_idx.to_string()]);
    assert!(rm_output.status.success());

    cleanup(&home);
}

// --- Xray-core validation tests (require xray installed) ---

#[test]
#[ignore] // Run with: cargo test -- --ignored
fn test_xray_validates_vmess_config() {
    let home = create_test_home();
    let vmess_link = "vmess://eyJhZGQiOiIxOTIuMTY4LjEuMSIsInBvcnQiOiI0NDMiLCJpZCI6ImExYjJjM2Q0LWU1ZjYtNzg5MC1hYmNkLWVmMDEyMzQ1Njc4OSIsImFpZCI6IjAiLCJzY3kiOiJhdXRvIiwibmV0Ijoid3MiLCJ0eXBlIjoibm9uZSIsImhvc3QiOiIiLCJwYXRoIjoiL3BhdGgiLCJ0bHMiOiJ0bHMiLCJzbmkiOiJleGFtcGxlLmNvbSIsImFscG4iOiIiLCJmcCI6IiIsInBzIjoiVGVzdCBWTWVzcyIsInYiOiIyIn0=";

    run_with_home(&home, &["import", vmess_link]);
    let _ = run_with_home(&home, &["connect"]);

    validate_xray_config(&home);
    cleanup(&home);
}

#[test]
#[ignore]
fn test_xray_validates_vless_config() {
    let home = create_test_home();
    let vless_link = "vless://a1b2c3d4-e5f6-7890-abcd-ef0123456789@example.com:443?security=tls&type=grpc&serviceName=mygrpc&sni=example.com#Test%20VLESS";

    run_with_home(&home, &["import", vless_link]);
    let _ = run_with_home(&home, &["connect"]);

    validate_xray_config(&home);
    cleanup(&home);
}

#[test]
#[ignore]
fn test_xray_validates_trojan_config() {
    let home = create_test_home();
    let trojan_link = "trojan://password123@example.com:443?security=tls&sni=example.com&type=ws&path=%2Fws#Test%20Trojan";

    run_with_home(&home, &["import", trojan_link]);
    let _ = run_with_home(&home, &["connect"]);

    validate_xray_config(&home);
    cleanup(&home);
}

fn validate_xray_config(home: &str) {
    // On macOS, dirs::config_dir() resolves to ~/Library/Application Support
    let config_path_mac = format!(
        "{}/Library/Application Support/v2rayr-cli/generated_config.json",
        home
    );
    let config_path_linux = format!("{}/.config/v2rayr-cli/generated_config.json", home);

    let config_path = if std::path::Path::new(&config_path_mac).exists() {
        config_path_mac
    } else if std::path::Path::new(&config_path_linux).exists() {
        config_path_linux
    } else {
        panic!("Generated config not found in either macOS or Linux path");
    };

    let xray_output = Command::new("xray")
        .args(["run", "-test", "-config", &config_path])
        .output()
        .expect("xray binary not found - install with: v2rayr core install");

    let stderr = String::from_utf8_lossy(&xray_output.stderr);
    let stdout = String::from_utf8_lossy(&xray_output.stdout);
    assert!(
        xray_output.status.success(),
        "xray config validation failed:\nstdout: {}\nstderr: {}",
        stdout,
        stderr
    );
}
