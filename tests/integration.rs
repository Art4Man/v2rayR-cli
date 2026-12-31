#[cfg(unix)]
mod window;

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

/// Helper: the v2rayr binary with args using a specific HOME
fn command_with_home(home: &str, args: &[&str]) -> Command {
    let xdg_config_home = format!("{home}/.config");
    let appdata = format!("{home}/AppData/Roaming");
    let localappdata = format!("{home}/AppData/Local");
    let config_dir = format!("{home}/v2rayr-cli-config");

    let mut command = Command::new(binary_path());
    command
        .args(args)
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", &xdg_config_home)
        .env("APPDATA", &appdata)
        .env("LOCALAPPDATA", &localappdata)
        .env("V2RAYR_CONFIG_DIR", &config_dir);
    command
}

fn run_with_home(home: &str, args: &[&str]) -> std::process::Output {
    command_with_home(home, args)
        .stdin(std::process::Stdio::null())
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
    assert!(!output.status.success());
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

    // The traffic counter listens there
    let clash = run_with_home(&home, &["config", "set", "inbound.socks_port", "10085"]);
    assert!(!clash.status.success());
    // Was a setting in 0.2
    let old = run_with_home(&home, &["config", "set", "core.enable_stats_api", "true"]);
    assert!(old.status.success());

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

/// Opens a port for the small server of a test. It is below the ports that the system hands out:
/// v2rayr takes one of those for a test core, and asks there until anybody answers.
fn listen() -> std::net::TcpListener {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let first = std::process::id();
    (0..10000)
        .map(|_| first.wrapping_add(NEXT.fetch_add(1, Ordering::Relaxed)))
        .map(|number| 20000 + (number % 10000) as u16)
        .find_map(|port| std::net::TcpListener::bind(("127.0.0.1", port)).ok())
        .expect("no free port")
}

/// Nobody listens there. A port that was free a moment ago can belong to another program by now.
const DEAD_PORT: &str = "1";

/// Runs a command that has to succeed and returns what it printed.
fn ok(home: &str, args: &[&str]) -> String {
    let output = run_with_home(home, args);
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{args:?}: {error}");
    String::from_utf8(output.stdout).unwrap()
}

fn fails(home: &str, args: &[&str]) -> String {
    let output = run_with_home(home, args);
    assert!(!output.status.success(), "{args:?} succeeded");
    String::from_utf8(output.stderr).unwrap()
}

fn rules(home: &str, ruleset: &str) -> Vec<serde_json::Value> {
    let json = ok(home, &["routing", "show", ruleset, "--output", "json"]);
    let ruleset: serde_json::Value = serde_json::from_str(&json).unwrap();
    ruleset["rules"].as_array().unwrap().clone()
}

#[test]
fn test_routing_manage_rulesets() {
    let home = &create_test_home();
    let copy = ["routing", "create", "Mine", "--copy-from"];
    ok(home, &[&copy[..], &["Bypass Iran"]].concat());
    assert_eq!(rules(home, "Mine"), rules(home, "default-bypass-iran"));
    ok(home, &["routing", "create", "Empty"]);
    assert!(rules(home, "Empty").is_empty());
    fails(home, &["routing", "create", "Mine"]);
    fails(home, &["routing", "create", " "]);
    fails(home, &["routing", "rename", "Empty", "Mine"]);
    ok(home, &["routing", "rename", "Empty", "Work"]);

    let edit = ["routing", "edit", "Work", "--final"];
    fails(home, &[&edit[..], &["nowhere"]].concat());
    ok(home, &[&edit[..], &["block"]].concat());
    fails(home, &["routing", "edit", "Work", "--domain-strategy", "x"]);
    let copy = ["routing", "create", "Copy", "--copy-from", "Work"];
    let strategy = ["--domain-strategy", "IPOnDemand"];
    ok(home, &[&copy[..], &strategy].concat());
    let json = ok(home, &["routing", "show", "Copy", "--output", "json"]);
    let copy: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(copy["final_outbound"], "block");
    assert_eq!(copy["domain_strategy"], "IPOnDemand");

    ok(home, &["routing", "set", "Work"]);
    let error = fails(home, &["routing", "delete", "Work"]);
    assert!(error.contains("active"), "{error}");
    ok(home, &["routing", "delete", "Mine"]);
    fails(home, &["routing", "show", "Mine"]);

    // A preset cannot disappear, it is restored
    let preset = "default-bypass-russia";
    let original = rules(home, preset);
    ok(home, &["routing", "rule-rm", "0", "--ruleset", preset]);
    ok(home, &["routing", "rename", preset, "Changed"]);
    let deleted = ok(home, &["routing", "delete", preset]);
    assert!(deleted.contains("built in"), "{deleted}");
    assert_eq!(rules(home, "Bypass Russia"), original);
    cleanup(home);
}

#[test]
fn test_routing_edit_rules() {
    let home = &create_test_home();
    ok(home, &["routing", "create", "Mine"]);
    let run = |command: &str, args: &[&str]| {
        let args = [&["routing", command, "--ruleset", "Mine"], args].concat();
        run_with_home(home, &args).status.success()
    };
    let tags = || -> Vec<String> {
        let rules = rules(home, "Mine");
        let tag = |r: &serde_json::Value| r["outbound_tag"].as_str().unwrap().to_string();
        rules.iter().map(tag).collect()
    };

    assert!(run(
        "rule-add",
        &["--outbound", "direct", "--ip", "geoip:ir"]
    ));
    assert!(run("rule-add", &["--outbound", "block", "--port", "25"]));
    let first = ["--outbound", "proxy", "--domain", "a.com", "--at", "0"];
    assert!(run("rule-add", &first));
    assert_eq!(tags(), ["proxy", "direct", "block"]);
    assert!(run("rule-move", &["0", "2"]));
    assert_eq!(tags(), ["direct", "block", "proxy"]);
    assert!(run(
        "rule-edit",
        &["1", "--port", "", "--network", "udp", "--name", "No UDP"]
    ));
    assert!(run("rule-disable", &["1"]));
    let rule = &rules(home, "Mine")[1];
    let expected = serde_json::json!({
        "remarks": "No UDP", "outbound_tag": "block", "network": "udp", "enabled": false
    });
    assert_eq!(*rule, expected);
    assert!(run("rule-enable", &["1"]));

    let before = rules(home, "Mine");
    for (command, args) in [
        ("rule-add", &["--outbound", "direct"][..]),
        ("rule-add", &["--outbound", "nope", "--port", "1"]),
        (
            "rule-add",
            &["--outbound", "direct", "--domain", "geosit:cn"],
        ),
        (
            "rule-add",
            &["--outbound", "direct", "--port", "1", "--at", "9"],
        ),
        ("rule-edit", &["0", "--ip", "10.0.0.0/99"]),
        ("rule-edit", &["1", "--network", ""]),
        ("rule-edit", &["9", "--port", "1"]),
        ("rule-move", &["0", "3"]),
        ("rule-enable", &["3"]),
        ("rule-rm", &["3"]),
    ] {
        assert!(!run(command, args), "{command} {args:?}");
    }
    assert_eq!(rules(home, "Mine"), before);
    cleanup(home);
}

#[test]
fn test_routing_import_and_export() {
    let home = &create_test_home();
    let file = format!("{home}/ruleset.json");
    ok(home, &["routing", "export", "Bypass Iran", "--file", &file]);
    let imported = ok(home, &["routing", "import", &file]);
    assert!(imported.contains("'Bypass Iran (2)'"), "{imported}");
    assert_eq!(rules(home, "Bypass Iran (2)"), rules(home, "Bypass Iran"));

    let v2rayn = r#"[
        {"remarks": "udp443", "outboundTag": "block", "port": "443", "network": "udp"},
        {"outboundTag": "direct", "process": ["xray/"], "domain": ["domain:a.com"]},
        {"port": "0-65535", "outboundTag": "proxy"}
    ]"#;
    let file = format!("{home}/v2rayn.json");
    std::fs::write(&file, v2rayn).unwrap();
    let output = run_with_home(home, &["routing", "import", &file]);
    let warnings = String::from_utf8_lossy(&output.stderr);
    assert!(warnings.contains("xray/"), "{warnings}");
    let imported = rules(home, "v2rayn");
    let enabled: Vec<bool> = imported.iter().map(|r| r["enabled"] == true).collect();
    // The last one is what the route does with everything else
    assert_eq!(enabled, [true, false]);

    // The same over HTTP
    let listener = listen();
    let url = format!(
        "http://{}/lists/work.json?x=1",
        listener.local_addr().unwrap()
    );
    let body = v2rayn.to_string();
    let server = std::thread::spawn(move || {
        use std::io::{Read, Write};
        let longer = body.replace("\"443\"", "\"444\"").replace("proxy", "block");
        for body in [body, longer] {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = stream.read(&mut [0; 4096]);
            let head = "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: ";
            let answer = format!("{head}{}\r\n\r\n{body}", body.len());
            stream.write_all(answer.as_bytes()).unwrap();
        }
    });
    ok(home, &["routing", "import", &url]);
    assert_eq!(rules(home, "work").len(), 2);

    // The address is kept. The name and the id stay, the rules are new.
    ok(home, &["routing", "rename", "work", "Office"]);
    ok(home, &["routing", "update", "Office"]);
    server.join().unwrap();
    let json = ok(home, &["routing", "show", "Office", "--output", "json"]);
    let office: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(office["url"], url);
    assert_eq!(office["final_outbound"], "block");
    assert_eq!(office["rules"][0]["port"], "444");
    fails(home, &["routing", "update", "Bypass Iran"]);

    let into = ["routing", "import", &file, "--into", "Office"];
    ok(home, &[&into[..], &["--append"]].concat());
    assert_eq!(rules(home, "Office").len(), 4);
    ok(home, &into);
    assert_eq!(rules(home, "Office").len(), 2);
    fails(home, &["routing", "edit", "Office", "--url", "x"]);

    let position = || {
        let json = ok(home, &["routing", "list", "--output", "json"]);
        let all: Vec<serde_json::Value> = serde_json::from_str(&json).unwrap();
        let index = all.iter().position(|r| r["remarks"] == "Office").unwrap();
        (index, all.len() - 1)
    };
    for (to, index) in [("top", 0), ("up", 0), ("down", 1), ("bottom", position().1)] {
        ok(home, &["routing", "move", "Office", to]);
        assert_eq!(position().0, index, "{to}");
    }
    fails(
        home,
        &["routing", "import", &format!("{home}/missing.json")],
    );
    cleanup(home);
}

#[test]
fn test_regional_ruleset_sets_direct_dns() {
    let home = &create_test_home();
    let dns = || -> String {
        let config = ok(home, &["config", "show"]);
        let config: serde_json::Value = serde_json::from_str(&config).unwrap();
        config["dns"]["direct_dns"].as_str().unwrap().to_string()
    };
    for (ruleset, expected) in [
        ("default-bypass-iran", "localhost"),
        ("default-bypass-russia", "77.88.8.8"),
        ("default-global", "77.88.8.8"),
        ("default-bypass-russia", "77.88.8.8"),
        ("default-bypass-cn", "223.5.5.5"),
    ] {
        ok(home, &["routing", "set", ruleset]);
        assert_eq!(dns(), expected, "{ruleset}");
    }
    ok(home, &["config", "set", "dns.direct_dns", "192.168.1.1"]);
    ok(home, &["routing", "set", "default-bypass-iran"]);
    assert_eq!(dns(), "192.168.1.1");
    cleanup(home);
}

#[test]
fn test_sub_add_fetches_servers() {
    use std::io::{Read, Write};
    let home = create_test_home();
    let listener = listen();
    let url = format!("http://{}/sub", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let _ = stream.read(&mut [0; 4096]);
        let body = "trojan://p@h:1#One\ntrojan://p@h:2#Two\n";
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        )
        .unwrap();
    });
    let output = run_with_home(&home, &["sub", "add", &url]);
    server.join().unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("2 servers"), "{stdout}");

    // Nobody answers: the subscription is kept and the failure reported
    let url = format!("http://127.0.0.1:{DEAD_PORT}/other");
    let output = run_with_home(&home, &["sub", "add", &url, "--remarks", "down"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("could not be fetched"));
    let list = run_with_home(&home, &["sub", "list", "--output", "plain"]);
    assert!(String::from_utf8_lossy(&list.stdout).contains("down"));
    cleanup(&home);
}

#[test]
fn test_sub_update_proxy_never_goes_directly() {
    let home = create_test_home();
    let listener = listen();
    let url = format!("http://{}/secret", listener.local_addr().unwrap());
    run_with_home(&home, &["config", "set", "inbound.socks_port", DEAD_PORT]);

    let server = std::thread::spawn(move || {
        drop(listener.accept().unwrap());
        listener
    });
    run_with_home(&home, &["sub", "add", &url]);
    let listener = server.join().unwrap();

    let output = run_with_home(&home, &["sub", "update", "--proxy"]);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("through the proxy: "), "{stderr}");
    assert!(!stderr.contains("directly"), "{stderr}");
    assert!(!stderr.contains("secret"), "{stderr}");
    listener.set_nonblocking(true).unwrap();
    assert!(listener.accept().is_err(), "it was requested directly");
    cleanup(&home);
}

/// Answers one request per body, with a quota header, and returns the URL.
fn serve_subscription(bodies: &'static [&'static str]) -> String {
    use std::io::{Read, Write};
    let listener = listen();
    let url = format!("http://{}/sub", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for body in bodies {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = stream.read(&mut [0; 4096]);
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\
                 Subscription-Userinfo: upload=1073741824; download=0; total=2147483648; expire=x\r\n\
                 Connection: close\r\n\r\n{}",
                body.len(),
                body
            )
            .unwrap();
        }
    });
    url
}

fn stdout(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn test_removed_server_is_replaced_and_quota_shown() {
    let home = create_test_home();
    let run = |args: &[&str]| run_with_home(&home, args);
    let url = serve_subscription(&[
        "trojan://p@h:1#One\ntrojan://p@h:2#Two\n",
        "trojan://p@h:2#Two\ntrojan://p@h:3#Three\n",
    ]);
    run(&["config", "set", "general.notifications", "false"]);
    // Nothing must be downloaded or started here
    run(&["config", "set", "core.xray_path", "/nonexistent"]);
    run(&["sub", "add", &url, "--remarks", "s"]);
    run(&["server", "select", "One"]);
    let list = stdout(&run(&["sub", "list", "--output", "plain"]));
    assert!(list.contains("50% of 2.0 GB used"), "{list}");

    assert!(run(&["sub", "update"]).status.success());
    let output = run(&["reconnect"]);
    let said = "'One' is no longer in its subscription. Using 'Two' instead";
    assert!(stdout(&output).contains(said), "{output:?}");

    // Without its subscription there is nothing to choose from
    run(&["sub", "rm", "s"]);
    let output = run(&["reconnect"]);
    assert!(String::from_utf8_lossy(&output.stderr).contains("no longer exists"));
    cleanup(&home);
}

#[test]
fn test_failed_servers_and_sorting() {
    let home = create_test_home();
    let run = |args: &[&str]| run_with_home(&home, args);
    let listener = listen();
    let alive = format!("trojan://p@{}#Alive", listener.local_addr().unwrap());
    let dead = format!("trojan://p@127.0.0.1:{DEAD_PORT}#dead");
    run(&["import", &dead, &alive]);
    let list = || stdout(&run(&["server", "list", "--output", "plain"]));

    // Nobody answered, so this may be the fault of this computer
    run(&["speed", "ping", "dead"]);
    assert!(!list().contains("failed"), "{}", list());
    run(&["speed", "ping"]);
    assert_eq!(list().matches("failed").count(), 1, "{}", list());
    assert!(run(&["server", "sort", "latency"]).status.success());
    assert!(list().lines().next().unwrap().contains("Alive"));
    assert!(run(&["server", "sort", "default"]).status.code() == Some(2));

    // An open port says nothing about the delay of the server
    run(&["server", "set", "Alive", "latency", "987"]);
    run(&["speed", "ping"]);
    assert!(list().contains("987ms"), "{}", list());

    // An edit may have repaired it
    run(&["server", "set", "dead", "port", "2"]);
    assert!(!list().contains("failed"), "{}", list());

    // Without a core nothing can be tested, so nothing may be deleted
    run(&["config", "set", "core.xray_path", "/nonexistent"]);
    run(&["config", "set", "core.singbox_path", "/nonexistent"]);
    let output = run(&["server", "prune", "--yes"]);
    assert!(!output.status.success());
    assert!(stdout(&output).contains("Not tested"), "{output:?}");
    assert_eq!(list().lines().count(), 2);
    cleanup(&home);
}

#[test]
fn test_app_log_keeps_failed_commands() {
    let home = create_test_home();
    assert!(ok(&home, &["logs", "--app"]).contains("Nothing was logged"));
    fails(&home, &["connect", "nowhere"]);
    let log = ok(&home, &["logs", "--app"]);
    assert!(log.contains("✗ Server not found: nowhere"), "{log}");
    ok(&home, &["config", "set", "logging.app_log", "false"]);
    fails(&home, &["connect", "elsewhere"]);
    let json = ok(&home, &["logs", "--app", "--output", "json"]);
    let events: Vec<serde_json::Value> = serde_json::from_str(&json).unwrap();
    assert_eq!(events.len(), 1, "{json}");
    cleanup(&home);
}

#[test]
fn test_unusable_and_repeated_entries_are_refused() {
    let home = create_test_home();
    let no_id = ["server", "add", "vless", "--address", "h", "--port", "443"];
    assert!(fails(&home, &no_id).contains("ID (UUID) is missing"));

    ok(
        &home,
        &[
            "import",
            "trojan://p@192.0.2.1:443#a",
            "trojan://p@192.0.2.2:443#b",
        ],
    );
    let group = ["server", "group", "Team", "--members", "a,b"];
    ok(&home, &group);
    assert!(fails(&home, &group).contains("already a group 'Team'"));
    ok(&home, &["server", "set", "Team", "members", "b"]);
    assert!(fails(&home, &["server", "set", "Team", "members", "Team"]).contains("a group itself"));
    let team = ok(&home, &["server", "show", "Team", "--output", "json"]);
    let team: serde_json::Value = serde_json::from_str(&team).unwrap();
    let b = ok(&home, &["server", "show", "b", "--output", "json"]);
    let b: serde_json::Value = serde_json::from_str(&b).unwrap();
    assert_eq!(team["members"], serde_json::json!([b["id"]]));

    let url = serve_subscription(&["trojan://p@192.0.2.3:443#c"]);
    ok(&home, &["sub", "add", &url, "--remarks", "Work"]);
    let error = json_error(&home, &["sub", "add", &url], 1);
    assert_eq!(error["code"], "already_exists");
    assert!(error["message"].as_str().unwrap().contains("'Work'"));
    assert_eq!(
        ok(&home, &["sub", "list", "--output", "plain"])
            .lines()
            .count(),
        1
    );
    cleanup(&home);
}

/// Runs without a PATH, so the tools that change the system proxy cannot be found.
#[test]
#[cfg(unix)]
fn test_a_system_proxy_that_cannot_be_changed() {
    let home = create_test_home();
    let config_dir = format!("{home}/v2rayr-cli-config");
    let run = |args: &[&str]| {
        Command::new(binary_path())
            .args(args)
            .env_clear()
            .env("PATH", &home)
            .env("HOME", &home)
            .env("V2RAYR_CONFIG_DIR", &config_dir)
            .output()
            .unwrap()
    };
    std::fs::create_dir_all(&config_dir).unwrap();
    let marker = format!("{config_dir}/system_proxy.active");
    for (text, active) in [("", true), ("unsure", false)] {
        std::fs::write(&marker, text).unwrap();
        let status = run(&["proxy", "status", "--output", "json"]);
        let status: serde_json::Value = serde_json::from_slice(&status.stdout).unwrap();
        assert_eq!(status["system_proxy"], active, "{text}");
        let output = run(&["disconnect"]);
        assert!(output.status.success(), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stderr).contains("could not be cleared"));
        assert!(std::path::Path::new(&marker).exists());
    }
    cleanup(&home);
}

#[test]
fn test_names_cannot_control_the_terminal() {
    let home = create_test_home();
    let link = "trojan://p@192.0.2.1:443?sni=%1B%5B2J#Ber%1B%5B31m%0Alin%07";
    let mut shown = ok(&home, &["import", link]);
    for args in [
        &["server", "list"][..],
        &["server", "list", "--output", "plain"],
        &["server", "show", "1"],
        &["server", "select", "1"],
        &["server", "rm", "1"],
    ] {
        shown += &ok(&home, args);
    }
    let is_bad = |c: char| c.is_control() && !matches!(c, '\n' | '\t');
    assert!(!shown.contains(is_bad), "{shown:?}");
    assert_eq!(shown.matches("Ber[31mlin").count(), 6, "{shown:?}");
    cleanup(&home);
}

fn json_error(home: &str, args: &[&str], exit: i32) -> serde_json::Value {
    let output = run_with_home(home, &[args, &["--output", "json"]].concat());
    assert_eq!(output.status.code(), Some(exit), "{args:?}: {output:?}");
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    json["error"].clone()
}

#[test]
fn test_scripts_get_one_json_document_and_exit_codes() {
    let home = create_test_home();
    let json = |args: &[&str]| -> serde_json::Value {
        let text = ok(&home, &[args, &["--output", "json"]].concat());
        serde_json::from_str(&text).unwrap_or_else(|e| panic!("{args:?}: {e}: {text}"))
    };
    let link = "trojan://secret@192.0.2.1:443#same";
    let other = "trojan://secret2@192.0.2.2:443#same";
    let imported = json(&["import", link, other]);
    let id = imported["imported"][1]["id"].as_str().unwrap();
    assert!(!json(&["server", "list"]).to_string().contains("secret"));
    assert_eq!(json(&["server", "select", id])["ok"], true);
    assert_eq!(json(&["sub", "list"]), serde_json::json!([]));
    assert_eq!(json(&["config", "show"])["inbound"]["socks_port"], 10808);
    let exported = json(&["export", id]);
    let exported = exported[0]["link"].as_str().unwrap();
    assert!(exported.starts_with("trojan://secret2@192.0.2.2:443?"));

    let status = json(&["status"]);
    assert_eq!(status["state"], "disconnected");
    assert_eq!(status["server_id"], id);
    let output = run_with_home(&home, &["status", "--check"]);
    assert_eq!(output.status.code(), Some(3));

    let error = json_error(&home, &["server", "show", "same"], 5);
    assert_eq!(error["code"], "ambiguous");
    assert_eq!(error["matches"].as_array().unwrap().len(), 2);
    let error = json_error(&home, &["connect", "nowhere"], 5);
    assert_eq!(error["code"], "server_not_found");
    assert_eq!(error["hint"], "v2rayr server list");
    assert_eq!(
        json_error(&home, &["sub", "show", "x"], 5)["code"],
        "subscription_not_found"
    );
    // Without a terminal, stdin is read; here it is empty
    json_error(&home, &["import"], 1);
    json_error(&home, &["config", "set", "inbound.socks_port", "x"], 1);
    cleanup(&home);
}

#[test]
fn test_import_from_stdin() {
    use std::io::Write;
    let home = create_test_home();
    for args in [&["import", "-"][..], &["import"]] {
        let mut child = Command::new(binary_path())
            .args(args)
            .env("HOME", &home)
            .env("V2RAYR_CONFIG_DIR", format!("{home}/v2rayr-cli-config"))
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let link = format!("trojan://x@192.0.2.{}:443#piped\n", args.len());
        child
            .stdin
            .take()
            .unwrap()
            .write_all(link.as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(stdout(&output).contains("Imported: 1"), "{output:?}");
    }
    cleanup(&home);
}

#[test]
fn test_subscription_with_several_addresses_headers_and_a_chain() {
    use std::io::{Read, Write};
    let home = create_test_home();
    let first = serve_subscription(&["trojan://p@h:1#One\n"; 3]);
    ok(&home, &["sub", "add", &first, "--remarks", "s"]);

    let listener = listen();
    let second = format!("http://{}/two", listener.local_addr().unwrap());
    ok(&home, &["sub", "set", "s", "more_urls", &second]);
    fails(&home, &["sub", "set", "s", "headers", "X-HWID: 7"]);
    ok(&home, &["sub", "set", "s", "headers", r#"{"X-HWID": "7"}"#]);
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut request = [0; 4096];
        let length = stream.read(&mut request).unwrap();
        let body = "trojan://p@h:1#One\ntrojan://p@h:2#Two\n";
        let length_header = format!("Content-Length: {}", body.len());
        write!(
            stream,
            "HTTP/1.1 200 OK\r\n{length_header}\r\nConnection: close\r\n\r\n{body}"
        )
        .unwrap();
        String::from_utf8_lossy(&request[..length]).to_lowercase()
    });
    let updated = ok(&home, &["sub", "update"]);
    assert!(updated.contains("2 servers"), "{updated}");
    let request = server.join().unwrap();
    assert!(request.contains("x-hwid: 7"), "{request}");

    // One address is gone now, which must not cost its servers
    let second = format!("http://127.0.0.1:{DEAD_PORT}/two");
    ok(&home, &["sub", "set", "s", "more_urls", &second]);
    let error = fails(&home, &["sub", "update"]);
    assert!(error.contains("Address 2"), "{error}");
    let servers = ok(&home, &["server", "list", "--output", "plain"]);
    assert!(servers.contains("Two"), "{servers}");

    ok(&home, &["import", "trojan://p@front.example:3#Front"]);
    ok(&home, &["sub", "set", "s", "via", "Front"]);
    let config = ok(&home, &["server", "config", "Two"]);
    assert!(config.contains("dialerProxy") && config.contains("front.example"));
    ok(&home, &["server", "rm", "Front"]);
    let error = fails(&home, &["server", "config", "Two"]);
    assert!(error.contains("no longer exists"), "{error}");
    cleanup(&home);
}

/// Nothing is downloaded, started or tested then.
fn use_no_cores(home: &str) {
    for core in ["core.xray_path", "core.singbox_path"] {
        ok(home, &["config", "set", core, "/nonexistent"]);
    }
}

#[test]
fn test_no_rule_stands_between_the_test_and_the_server() {
    let home = create_test_home();
    ok(&home, &["import", "trojan://p@h:1#One"]);
    ok(&home, &["routing", "create", "Mine", "--final", "block"]);
    ok(&home, &["routing", "set", "Mine"]);
    let config = |args: &[&str]| -> serde_json::Value {
        let args = [&["server", "config", "One"], args].concat();
        serde_json::from_str(&ok(&home, &args)).unwrap()
    };
    let xray = config(&[]);
    let own = xray["inbounds"].as_array().unwrap().last().unwrap();
    assert_eq!(own["listen"], "127.0.0.1", "{own}");
    let expected = serde_json::json!({ "inboundTag": [own["tag"]], "outboundTag": "proxy" });
    assert_eq!(xray["routing"]["rules"][0], expected);

    ok(&home, &["config", "set", "core.default_core", "singbox"]);
    let singbox = config(&[]);
    let own = singbox["inbounds"].as_array().unwrap().last().unwrap();
    assert_eq!(own["listen"], "127.0.0.1", "{own}");
    let rules = singbox["route"]["rules"].as_array().unwrap();
    let first = rules.iter().find(|rule| rule["action"].is_null()).unwrap();
    let expected = serde_json::json!({ "inbound": [own["tag"]], "outbound": "proxy" });
    assert_eq!(*first, expected);

    // Nobody uses the server in direct mode
    ok(&home, &["config", "set", "routing.routing_mode", "direct"]);
    assert_eq!(config(&[])["inbounds"].as_array().unwrap().len(), 2);
    cleanup(&home);
}

/// The names of the fallback servers in their order, the 1st server included.
fn fallback_order(home: &str) -> Vec<String> {
    let json = ok(home, &["fallback", "--output", "json"]);
    let json: serde_json::Value = serde_json::from_str(&json).unwrap();
    let servers = json["servers"].as_array().unwrap();
    let place = |s: &serde_json::Value| format!("{} {}", s["place"], s["name"].as_str().unwrap());
    servers.iter().map(place).collect()
}

#[test]
fn test_fallback_servers_are_chosen_in_an_order() {
    let home = create_test_home();
    use_no_cores(&home);
    let link = |number: usize, name: &str| format!("trojan://p@192.0.2.{number}:443#{name}");
    for (number, name) in (1..).zip(["First", "Second", "Third", "Fourth"]) {
        ok(&home, &["import", &link(number, name)]);
    }
    ok(&home, &["server", "select", "First"]);

    // As long as nobody turns it on, there is nothing to see of it
    let text = ok(&home, &["fallback"]);
    assert!(text.starts_with("Fallback servers: off\n1st: First\n"));
    assert!(text.contains("v2rayr fallback set"), "{text}");
    assert!(!ok(&home, &["server", "list"]).contains("Place"));
    let text = ok(&home, &["config", "set", "general.fallback", "true"]);
    assert!(text.contains("v2rayr fallback set"), "{text}");
    ok(&home, &["fallback", "off"]);

    // Choosing servers turns it on. The 1st one cannot stand in for itself
    let output = run_with_home(&home, &["fallback", "set", "First", "Second", "Third"]);
    assert!(output.status.success(), "{output:?}");
    let text = stdout(&output);
    assert!(text.contains("'First' is your 1st server already"));
    assert!(text.ends_with("Fallback servers: on\n1st: First\n2nd: Second\n3rd: Third\n"));
    let warnings = String::from_utf8_lossy(&output.stderr);
    // One warning for all of them on a computer without internet, or one for each
    assert!(warnings.contains("not tested"), "{warnings}");
    let table = ok(&home, &["server", "list"]);
    assert!(["Place", "1st", "2nd", "3rd"]
        .iter()
        .all(|t| table.contains(t)));
    let plain = ok(&home, &["server", "list", "--output", "plain"]);
    assert!(!plain.contains("2nd"), "scripts count the columns: {plain}");

    ok(&home, &["fallback", "add", "Fourth"]);
    ok(&home, &["fallback", "rm", "Second"]);
    assert_eq!(fallback_order(&home), ["1 First", "2 Third", "3 Fourth"]);
    // The old 1st server is not lost when another one takes its place
    ok(&home, &["server", "select", "Fourth"]);
    assert_eq!(fallback_order(&home), ["1 Fourth", "2 Third", "3 First"]);
    let text = ok(&home, &["server", "rm", "Third"]);
    let expected = "Server removed: Third, your 2nd server\nChoose another one with: ";
    assert!(text.starts_with(expected), "{text}");
    assert_eq!(fallback_order(&home), ["1 Fourth", "2 First"]);

    // The choice stays when it is turned off
    let text = ok(&home, &["fallback", "off"]);
    assert!(text.contains("2nd: First"), "{text}");
    assert!(text.contains("v2rayr fallback on"), "{text}");
    assert!(!ok(&home, &["server", "list"]).contains("Place"));
    assert!(ok(&home, &["fallback", "on"]).contains("Fallback servers: on"));
    cleanup(&home);
}

#[test]
fn test_fallback_servers_that_cannot_be_used_are_refused() {
    let home = create_test_home();
    use_no_cores(&home);
    let links = ["trojan://p@192.0.2.1:443#a", "trojan://p@192.0.2.2:443#b"];
    ok(&home, &["import", links[0], links[1]]);
    ok(&home, &["server", "select", "a"]);
    let message = |args: &[&str], exit: i32| {
        let error = json_error(&home, &[&["fallback"], args].concat(), exit);
        error["message"].as_str().unwrap().to_string()
    };
    assert!(message(&["set", "a"], 1).contains("other servers than the 1st"));
    assert!(message(&["set", "b", "nowhere"], 5).contains("nowhere"));
    assert!(message(&["rm", "b"], 1).contains("not one of the chosen"));
    assert!(message(&["rm", "a"], 1).contains("your 1st server"));

    // Nothing can tell whether the server of a complete configuration works
    ok(&home, &["import", "trojan://p@192.0.2.3:443#full"]);
    let raw = r#"{"outbounds": []}"#;
    ok(&home, &["server", "set", "full", "raw_xray", raw]);
    assert!(message(&["add", "full"], 1).contains("complete custom config"));

    // Ids in the wrong order are too easy to write by hand
    let args = ["config", "set", "general.fallback_servers", "b"];
    assert!(fails(&home, &args).contains("v2rayr fallback set"));
    assert_eq!(fallback_order(&home), ["1 a"]);
    cleanup(&home);
}

#[test]
fn test_fallback_servers_survive_changes_of_the_list() {
    let home = create_test_home();
    use_no_cores(&home);
    ok(&home, &["config", "set", "general.notifications", "false"]);
    let url = serve_subscription(&[
        "trojan://p@h:1#One\ntrojan://p@h:2#Two\ntrojan://p@h:3#Three\n",
        "trojan://p@h:1#One\ntrojan://p@h:3#Three\n",
        "trojan://p@h:3#Three\n",
    ]);
    ok(&home, &["sub", "add", &url, "--remarks", "s"]);
    ok(&home, &["server", "select", "One"]);
    ok(&home, &["fallback", "set", "Two", "Three"]);

    let output = run_with_home(&home, &["sub", "update"]);
    assert!(output.status.success(), "{output:?}");
    let warning = String::from_utf8_lossy(&output.stderr);
    let expected = "Your 2nd server 'Two' is no longer offered";
    assert!(warning.contains(expected), "{warning}");
    assert_eq!(fallback_order(&home), ["1 One", "2 Three"]);

    // The next one in the order comes before the fastest of the subscription
    ok(&home, &["import", "trojan://p@192.0.2.1:443#Own"]);
    ok(&home, &["fallback", "set", "Own"]);
    ok(&home, &["sub", "update"]);
    let output = stdout(&run_with_home(&home, &["reconnect"]));
    let expected = "'One' is no longer in its subscription. Using your 2nd server 'Own' instead";
    assert!(output.contains(expected), "{output}");

    // Two subscriptions offer the same server. The chosen one stays
    let url = serve_subscription(&["trojan://p@h:3#Twin\n"]);
    ok(&home, &["sub", "add", &url, "--remarks", "other"]);
    ok(&home, &["server", "select", "Own"]);
    ok(&home, &["fallback", "set", "Twin"]);
    assert!(ok(&home, &["server", "dedupe"]).contains("- Three"));
    assert_eq!(fallback_order(&home), ["1 Own", "2 Twin"]);

    let text = ok(&home, &["sub", "rm", "other"]);
    let expected = "(and its servers, also your 2nd server)\nChoose another one with: ";
    assert!(text.contains(expected), "{text}");
    assert_eq!(fallback_order(&home), ["1 Own"]);
    let text = ok(&home, &["server", "rm", "Own"]);
    assert_eq!(text, "Server removed: Own, your 1st server\n");
    cleanup(&home);
}

/// Files that the tests of servers left behind.
fn probe_files(home: &str) -> Vec<String> {
    ["", "/logs"]
        .iter()
        .filter_map(|dir| std::fs::read_dir(format!("{home}/v2rayr-cli-config{dir}")).ok())
        .flat_map(|files| files.flatten())
        .map(|file| file.file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with("probe-"))
        .collect()
}

#[test]
fn files_of_an_old_test_are_deleted_at_the_next_start() {
    let home = create_test_home();
    std::fs::create_dir_all(format!("{home}/v2rayr-cli-config/logs")).unwrap();
    for name in ["probe-1.json", "probe-2.json.3.tmp", "logs/probe-1.log"] {
        std::fs::write(format!("{home}/v2rayr-cli-config/{name}"), "secret").unwrap();
    }
    ok(&home, &["status"]);
    assert_eq!(probe_files(&home), Vec::<String>::new());
    cleanup(&home);
}

/// Stands in for a core. A test waits for it until somebody ends the test.
#[cfg(unix)]
struct FakeCore {
    path: String,
}

#[cfg(unix)]
impl FakeCore {
    /// `behavior` is what the shell runs in place of a test core.
    fn install(home: &str, name: &str, setting: &str, behavior: &str) -> Self {
        use std::os::unix::fs::PermissionsExt;
        let path = format!("{home}/{name}");
        let script = format!(
            "#!/bin/sh\ncase \"$*\" in *probe-*) echo $$ > \"$0.pid\"; {behavior};; esac\n"
        );
        std::fs::write(&path, script).unwrap();
        let executable = std::fs::Permissions::from_mode(0o755);
        std::fs::set_permissions(&path, executable).unwrap();
        ok(home, &["config", "set", setting, &path]);
        Self { path }
    }

    fn pid(&self) -> Option<i32> {
        let pid = std::fs::read_to_string(format!("{}.pid", self.path)).ok()?;
        pid.trim().parse().ok()
    }

    fn is_running(&self) -> bool {
        // SAFETY: signal 0 only asks whether the process exists
        self.pid()
            .is_some_and(|pid| unsafe { libc::kill(pid, 0) } == 0)
    }

    fn wait_until_running(&self) {
        let started = std::time::Instant::now();
        while !self.is_running() {
            assert!(started.elapsed().as_secs() < 20, "no test core");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
}

/// A core that never gets ready, and one server for it.
#[cfg(unix)]
fn install_silent_core(home: &str) -> FakeCore {
    let id = "a1b2c3d4-e5f6-7890-abcd-ef0123456789";
    let link = format!("vless://{id}@192.0.2.1:443?security=tls#silent");
    ok(home, &["import", &link]);
    // Ends by itself, in case that v2rayr does not do it
    FakeCore::install(home, "xray", "core.xray_path", "exec sleep 60")
}

#[test]
#[cfg(unix)]
fn a_closed_window_ends_the_test_that_runs_in_it() {
    for (key, closed) in [("P", true), ("b", true), ("P", false), ("b", false)] {
        let home = create_test_home();
        let core = install_silent_core(&home);
        let mut window = window::Window::open(&mut command_with_home(&home, &[]));
        window.wait_until(|screen| screen.contains("silent"));
        window.press(key);
        window.wait_until(|_| core.is_running());
        assert!(!probe_files(&home).is_empty());

        let status = match closed {
            true => window.close(),
            false => window.kill(),
        };
        assert_eq!(status.code(), Some(130), "{key}, closed: {closed}");
        assert!(!core.is_running(), "{key}, closed: {closed}");
        assert_eq!(probe_files(&home), Vec::<String>::new());
        let leave_alternate_screen = "\x1b[?1049l";
        assert_eq!(window.screen.contains(leave_alternate_screen), !closed);
        cleanup(&home);
    }
}

#[test]
#[cfg(unix)]
fn a_closed_pipe_ends_the_test_that_writes_to_it() {
    let home = create_test_home();
    let core = install_silent_core(&home);
    // The other core gives up while the first one still runs, which prints a result
    ok(&home, &["import", "hy2://pass@192.0.2.1:443#fails"]);
    let failing = "sleep 1; exit 1";
    let failing = FakeCore::install(&home, "sing-box", "core.singbox_path", failing);

    let mut command = command_with_home(&home, &["speed", "ping", "--all", "--real"]);
    command.stdout(std::process::Stdio::piped());
    command.stderr(std::process::Stdio::piped());
    let mut child = command.spawn().unwrap();
    let reader = child.stdout.take();
    core.wait_until_running();
    drop(reader);
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    assert!(failing.pid().is_some() && !core.is_running());
    assert_eq!(probe_files(&home), Vec::<String>::new());
    cleanup(&home);
}

#[test]
#[cfg(unix)]
fn a_start_does_not_disturb_the_test_of_another_window() {
    let home = create_test_home();
    let core = install_silent_core(&home);
    let mut command = command_with_home(&home, &["speed", "ping", "--all", "--real"]);
    let mut child = command.stdout(std::process::Stdio::null()).spawn().unwrap();
    core.wait_until_running();
    let files = probe_files(&home);
    ok(&home, &["status"]);
    assert_eq!(files.len(), 2);
    assert_eq!(probe_files(&home), files);

    // SAFETY: kill() has no memory-safety requirements
    unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
    assert_eq!(child.wait().unwrap().code(), Some(130));
    assert!(!core.is_running());
    assert_eq!(probe_files(&home), Vec::<String>::new());
    cleanup(&home);
}
