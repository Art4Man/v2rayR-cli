//! Tests against the real Xray and sing-box binaries.
//!
//! They need both cores and the geo files in one directory:
//!   V2RAYR_CONFIG_DIR=/tmp/cores v2rayr core install
//!   V2RAYR_CONFIG_DIR=/tmp/cores v2rayr core install-singbox
//!   V2RAYR_TEST_CORES=/tmp/cores/bin cargo test --test cores -- --ignored
//!
//! With V2RAYR_TEST_KILL_SWITCH=1 one of them blocks the internet of this computer for a minute.
//! On Linux another one does the same in networks of its own.

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const UUID: &str = "a1b2c3d4-e5f6-7890-abcd-ef0123456789";

struct Env {
    dir: tempfile::TempDir,
    cores: PathBuf,
    servers: Vec<Child>,
}

impl Env {
    fn new() -> Self {
        let cores = std::env::var_os("V2RAYR_TEST_CORES").expect("V2RAYR_TEST_CORES is not set");
        let env = Self {
            dir: tempfile::tempdir().unwrap(),
            cores: std::path::absolute(cores).unwrap(),
            servers: Vec::new(),
        };
        std::fs::create_dir(env.dir.path().join("bin")).unwrap();
        env.ok(&["config", "set", "general.notifications", "false"]);
        for name in ["geoip.dat", "geosite.dat"] {
            std::fs::copy(env.cores.join(name), env.dir.path().join("bin").join(name)).unwrap();
        }
        env.ok(&[
            "config",
            "set",
            "core.xray_path",
            path_str(&env.core("xray")),
        ]);
        env.ok(&[
            "config",
            "set",
            "core.singbox_path",
            path_str(&env.core("sing-box")),
        ]);
        env
    }

    fn core(&self, name: &str) -> PathBuf {
        self.cores
            .join(format!("{}{}", name, std::env::consts::EXE_SUFFIX))
    }

    fn file(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_v2rayr"));
        command.args(args);
        command.env("V2RAYR_CONFIG_DIR", self.dir.path());
        let path = std::env::var_os("PATH").unwrap_or_default();
        let dirs = std::iter::once(self.file("tools")).chain(std::env::split_paths(&path));
        command.env("PATH", std::env::join_paths(dirs).unwrap());
        command
    }

    /// Puts a program before the real one. It only writes down how it is called.
    #[cfg(unix)]
    fn replace_tool(&self, name: &str, output: &str) {
        use std::os::unix::fs::PermissionsExt;
        let file = self.file("tools").join(name);
        std::fs::create_dir_all(self.file("tools")).unwrap();
        let calls = self.file("tool-calls");
        let script = format!(
            "#!/bin/sh\necho {name} \"$@\" >> '{}'\nprintf '{output}'\n",
            calls.display()
        );
        std::fs::write(&file, script).unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn tool_calls(&self) -> String {
        std::fs::read_to_string(self.file("tool-calls")).unwrap_or_default()
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }

    fn ok(&self, args: &[&str]) -> String {
        let output = self.run(args);
        assert!(output.status.success(), "{:?}: {}", args, text(&output));
        String::from_utf8(output.stdout).unwrap()
    }

    /// Runs a core subcommand and returns its output.
    fn tool(&self, core: &str, args: &[&str]) -> String {
        let output = Command::new(self.core(core)).args(args).output().unwrap();
        assert!(output.status.success(), "{:?}: {}", args, text(&output));
        text(&output)
    }

    fn start_server(&mut self, core: &str, config: Value, ports: &[u16]) {
        let path = self.file(&format!("server-{}.json", core));
        std::fs::write(&path, config.to_string()).unwrap();
        let child = Command::new(self.core(core))
            .args(["run", "-c", path_str(&path)])
            .stdin(Stdio::null())
            .stdout(std::fs::File::create(self.file("server.log")).unwrap())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        self.servers.push(child);
        for port in ports {
            let started = Instant::now();
            while TcpStream::connect(("127.0.0.1", *port)).is_err() {
                let log = std::fs::read_to_string(self.file("server.log")).unwrap();
                assert!(started.elapsed() < Duration::from_secs(10), "{core}: {log}");
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }

    /// Fails with the core's own message if it rejects the config of `server`.
    fn validate(&self, server: &str, tun: bool) -> Result<(), String> {
        let mut args = vec!["server", "config", server];
        if tun {
            args.push("--tun");
        }
        let output = self.run(&args);
        if !output.status.success() {
            return Err(text(&output));
        }
        let config: Value = serde_json::from_slice(&output.stdout).unwrap();
        let is_singbox = config["route"].is_object();
        let path = self.file(&format!("check-{}-{}.json", server, tun));
        std::fs::write(&path, config.to_string()).unwrap();
        let output = if is_singbox {
            Command::new(self.core("sing-box"))
                .args(["--disable-color", "check", "-c", path_str(&path)])
                .output()
        } else {
            Command::new(self.core("xray"))
                .args(["run", "-test", "-c", path_str(&path)])
                .env("XRAY_LOCATION_ASSET", self.file("bin"))
                .output()
        }
        .unwrap();
        // sing-box warns about options that a later version removes. Xray also calls whole
        // protocols deprecated, which is up to the server.
        let message = text(&output);
        if output.status.success() && !(is_singbox && message.contains("deprecated")) {
            return Ok(());
        }
        Err(message)
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        self.run(&["disconnect"]);
        for server in &mut self.servers {
            let _ = server.kill();
            let _ = server.wait();
        }
    }
}

fn kill(pid: u64) {
    let pid = pid.to_string();
    let mut command = match cfg!(windows) {
        true => Command::new("taskkill"),
        false => Command::new("kill"),
    };
    command.args(match cfg!(windows) {
        true => ["/F", "/PID", &pid],
        false => ["-s", "KILL", &pid],
    });
    assert!(command.output().unwrap().status.success());
}

fn path_str(path: &Path) -> &str {
    path.to_str().unwrap()
}

fn text(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

/// Free for TCP and UDP, Windows reserves ranges for only one of them. Below the ports that
/// systems give to outgoing connections: those of other tests could take one during a reconnect.
/// The next few stay unused, because a tunnel takes the ports after the one it is given.
fn free_port() -> u16 {
    static NEXT: AtomicU16 = AtomicU16::new(0);
    let first = std::process::id() as u16;
    loop {
        let offset = first.wrapping_add(NEXT.fetch_add(8, Ordering::Relaxed));
        let port = 20000 + offset % 10000;
        let is_free = TcpListener::bind(("127.0.0.1", port)).is_ok();
        if is_free && UdpSocket::bind(("127.0.0.1", port)).is_ok() {
            return port;
        }
    }
}

/// Value after `label` in the output of a key generator.
fn value_of(output: &str, label: &str) -> String {
    let line = output.lines().find(|l| l.contains(label)).unwrap();
    let value = line.split_once(':').unwrap().1;
    value.trim().trim_matches(['"', ',']).to_string()
}

#[test]
#[ignore = "needs the cores"]
fn cores_accept_every_protocol_and_transport() {
    let env = Env::new();
    let key = value_of(&env.tool("xray", &["x25519"]), "PublicKey");
    let pin = "ab".repeat(32);
    let reality = format!("security=reality&sni=example.com&pbk={key}&sid=0123&fp=chrome");
    let vless = |query: &str| format!("vless://{UUID}@example.com:443?{query}");
    let mut links = vec![
        vless("type=tcp&security=none"),
        vless(&format!("type=tcp&flow=xtls-rprx-vision&{reality}")),
        vless(&format!("type=grpc&serviceName=svc&{reality}")),
        vless(&format!("type=xhttp&path=/x&mode=auto&{reality}")),
        vless("type=ws&security=tls&path=/ws?ed=2048&host=h.com&sni=h.com&alpn=http/1.1"),
        vless("type=httpupgrade&security=tls&path=/up&host=h.com"),
        vless("type=grpc&security=tls&serviceName=svc&fp=firefox"),
        vless("type=h2&security=tls&path=/h2&host=h.com"),
        vless("type=quic&security=tls"),
        format!("vless://{UUID}@192.168.1.1:1?type=kcp&headerType=wechat-video&seed=secret"),
        format!("vless://{UUID}@192.168.1.1:2?type=tcp&headerType=http&host=h.com&path=/"),
        vless("type=tcp&security=tls&allowInsecure=1"),
        vless(&format!("type=tcp&security=tls&pcs={pin}")),
        "vless://a1b2c3d4-e5f6-7890-abcd-ef0123456789@[2001:db8::1]:443?security=tls&sni=h.com"
            .to_string(),
        "trojan://pa%40ss@example.com:443?security=tls&sni=h.com&type=ws&path=/t".to_string(),
        "trojan://pass@example.com:443?security=tls&type=grpc&serviceName=s".to_string(),
        "ss://aes-256-gcm:pass@example.com:8388".to_string(),
        "ss://chacha20-ietf-poly1305:pass@example.com:8388?plugin=obfs-local%3Bobfs%3Dhttp%3Bobfs-host%3Dh.com"
            .to_string(),
        "ss://2022-blake3-aes-128-gcm:MTIzNDU2Nzg5MDEyMzQ1Ng%3D%3D@example.com:8388".to_string(),
        "hy2://pass@example.com:443?sni=h.com&insecure=1&obfs=salamander&obfs-password=salt"
            .to_string(),
        "hy2://pass@example.com:443,20000-30000?sni=h.com".to_string(),
        format!("tuic://{UUID}:pass@example.com:443?congestion_control=bbr&udp_relay_mode=native&alpn=h3&sni=h.com"),
        "anytls://pass@example.com:443?sni=h.com&insecure=1".to_string(),
        "socks://dXNlcjpwYXNz@example.com:1080".to_string(),
    ];
    let private = value_of(&env.tool("xray", &["x25519"]), "PrivateKey");
    let to_std = |key: &str| format!("{}%3D", key.replace('-', "%2B").replace('_', "%2F"));
    links.push(format!(
        "wireguard://{}@example.com:51820?publickey={}&address=172.16.0.2/32,fd00::2/128&reserved=1,2,3&mtu=1280",
        to_std(&private),
        to_std(&key)
    ));
    for network in ["tcp", "ws", "grpc", "httpupgrade"] {
        let config = json!({"v": "2", "ps": network, "add": "example.com", "port": "443", "id": UUID,
            "aid": "0", "scy": "auto", "net": network, "type": "none", "host": "h.com",
            "path": "/p", "tls": "tls", "sni": "h.com"});
        links.push(format!("vmess://{}", base64(config.to_string().as_bytes())));
    }

    links.push(format!(
        "hy2://pass@example.com?insecure=1&pinSHA256={pin}&obfs=salamander&obfs-password=salt&mport=20000-30000&up=50&down=100"
    ));

    let mut args = vec!["import"];
    args.extend(links.iter().map(String::as_str));
    let imported = env.ok(&args);
    let expected = format!("Imported: {}", links.len());
    assert!(imported.contains(&expected), "{imported}");

    let check_all = |variant: &str, tun: bool| {
        let failures: Vec<String> = std::thread::scope(|scope| {
            let mut handles = Vec::new();
            for worker in 0..4 {
                let (env, links) = (&env, &links);
                handles.push(scope.spawn(move || {
                    let mine = (worker..links.len()).step_by(4);
                    mine.filter_map(|i| {
                        let error = env.validate(&(i + 1).to_string(), tun).err()?;
                        Some(format!("[{variant}] {}\n{}", links[i], error))
                    })
                    .collect::<Vec<_>>()
                }));
            }
            handles
                .into_iter()
                .flat_map(|h| h.join().unwrap())
                .collect()
        });
        assert!(failures.is_empty(), "{}", failures.join("\n\n"));
    };

    check_all("default", false);
    check_all("tun", true);
    for (key, value) in [
        ("general.system_proxy_enabled", "false"),
        ("inbound.allow_lan", "true"),
        ("inbound.lan_password", "secret"),
        ("inbound.dest_override", "http,tls,quic,fakedns"),
        ("dns.remote_dns", "tls://1.1.1.1"),
        ("dns.direct_dns", "https://dns.alidns.com/dns-query"),
        ("dns.bootstrap_dns", "223.5.5.5"),
        ("dns.fake_ip", "true"),
        ("dns.query_strategy", "UseIPv4"),
        ("routing.domain_strategy", "IPIfNonMatch"),
        ("fragment.enabled", "true"),
    ] {
        env.ok(&["config", "set", key, value]);
    }
    env.ok(&["routing", "set", "default-bypass-iran"]);
    env.ok(&[
        "routing",
        "rule-add",
        "--outbound",
        "block",
        "--protocol",
        "bittorrent",
    ]);
    env.ok(&[
        "routing",
        "rule-add",
        "--outbound",
        "direct",
        "--domain",
        "domain:a.com,full:b.com,keyword:c,regexp:^d,e.com",
        "--ip",
        "10.0.0.0/8,1.1.1.1",
        "--port",
        "80,1000-2000",
        "--network",
        "tcp,udp",
    ]);
    check_all("everything", false);
    check_all("everything, tun", true);
    env.ok(&["config", "set", "routing.mode", "global"]);
    check_all("global", false);
    env.ok(&["config", "set", "routing.mode", "direct"]);
    check_all("direct", false);

    // Groups and chains, on the core their members need
    env.ok(&["config", "set", "routing.mode", "rule"]);
    env.ok(&["server", "group", "xray-group", "--members", "2,4,15"]);
    env.ok(&["server", "group", "singbox-group", "--members", "1,20,22"]);
    env.ok(&["server", "set", "1", "via", "3"]);
    env.ok(&["server", "set", "14", "via", "3"]);
    env.ok(&["server", "set", "17", "via", "20"]);
    env.ok(&["server", "set", "14", "exit", "2"]);
    env.ok(&["server", "set", "17", "exit", "22"]);
    env.ok(&["server", "set", "5", "mux_enabled", "true"]);
    env.ok(&["server", "set", "15", "mux_enabled", "true"]);
    for server in ["xray-group", "singbox-group", "1", "14", "17", "5", "15"] {
        env.validate(server, false).unwrap();
        env.validate(server, true).unwrap();
    }
    env.ok(&["config", "set", "core.default_core", "singbox"]);
    for server in ["xray-group", "singbox-group", "1", "14", "17", "5", "15"] {
        env.validate(server, false).unwrap();
    }
}

/// Every preset with the direct DNS it brings along, and a list made for v2rayN.
#[test]
#[ignore = "needs the cores"]
fn cores_accept_rulesets() {
    let env = Env::new();
    let list = env.file("v2rayn.json");
    let rules = json!([
        {"remarks": "udp443", "outboundTag": "block", "port": "443", "network": "udp"},
        {"outboundTag": "direct", "protocol": ["bittorrent"]},
        {"outboundTag": "proxy", "domain": ["api.ip.sb", "domain:dns.google", "geosite:google"]},
        {"outboundTag": "direct", "ip": ["223.5.5.5", "2400:3200::1", "224.0.0.0/3", "geoip:private"]},
        {"outboundTag": "direct", "domain": ["#note", "geosite:private", "regexp:^a{1<COMMA>2}\\.b$"]},
        {"outboundTag": "block", "ip": ["!0.0.0.0/1", "!geoip:ir", "5.5.5.5"], "port": "81"},
        {"outboundTag": "direct", "domain": ["domain:lookup.test"], "ruleType": 2},
        {"outboundTag": "proxy", "domain": ["domain:route.test"], "ruleType": 1},
        {"outboundTag": "direct", "domain": ["geosite:no-such-list"]},
        {"outboundTag": "direct", "process": ["xray/"]},
        {"outboundTag": "direct", "process": ["curl", "/usr/bin/ssh", "/opt/a b/"], "inboundTag": ["socks"]},
        {"remarks": "rest", "port": "0-65535", "outboundTag": "direct"}
    ]);
    std::fs::write(&list, rules.to_string()).unwrap();
    let import = env.run(&["routing", "import", path_str(&list), "--name", "v2rayN"]);
    let warnings = text(&import);
    assert!(warnings.contains("no-such-list"), "{warnings}");
    assert!(warnings.contains("xray/"), "{warnings}");
    env.ok(&[
        "import",
        &format!("vless://{UUID}@example.com:443?security=tls"),
    ]);

    for (name, last) in [("direct", "direct"), ("blocked", "block")] {
        let args = [
            "routing",
            "create",
            name,
            "--copy-from",
            "v2rayN",
            "--final",
            last,
        ];
        env.ok(&[&args[..], &["--domain-strategy", "IPIfNonMatch"]].concat());
    }

    for strategy in ["AsIs", "IPOnDemand"] {
        env.ok(&["config", "set", "routing.domain_strategy", strategy]);
        for core in ["xray", "singbox"] {
            env.ok(&["config", "set", "core.default_core", core]);
            for ruleset in [
                "default-bypass-cn",
                "default-bypass-iran",
                "default-bypass-russia",
                "default-global",
                "v2rayN",
                "direct",
                "blocked",
            ] {
                env.ok(&["routing", "set", ruleset]);
                for tun in [false, true] {
                    let result = env.validate("1", tun);
                    result.unwrap_or_else(|e| panic!("{ruleset}, {core}, tun {tun}: {e}"));
                }
            }
        }
    }
    let add = ["routing", "rule-add", "--outbound", "direct", "--ip"];
    let output = env.run(&[&add[..], &["geoip:nowhere"]].concat());
    assert!(!output.status.success());
}

fn base64(data: &[u8]) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    data.chunks(3)
        .map(|chunk| {
            let bytes = [
                chunk[0],
                *chunk.get(1).unwrap_or(&0),
                *chunk.get(2).unwrap_or(&0),
            ];
            let n = u32::from_be_bytes([0, bytes[0], bytes[1], bytes[2]]);
            (0..4)
                .map(|i| match i <= chunk.len() {
                    true => ALPHABET[(n >> (18 - 6 * i)) as usize & 63] as char,
                    false => '=',
                })
                .collect::<String>()
        })
        .collect()
}

/// Answers every HTTP request with a fixed body.
fn start_origin() -> u16 {
    start_slow_origin(Duration::ZERO)
}

fn start_slow_origin(delay: Duration) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            std::thread::spawn(move || answer(stream, delay));
        }
    });
    port
}

fn answer(mut stream: TcpStream, delay: Duration) {
    let mut request = Vec::new();
    let mut buffer = [0; 1024];
    while let Ok(n @ 1..) = stream.read(&mut buffer) {
        request.extend_from_slice(&buffer[..n]);
        if request.ends_with(b"\r\n\r\n") {
            request.clear();
            std::thread::sleep(delay);
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 6\r\n\r\norigin");
        }
    }
}

/// Requests a host that only exists behind the test servers.
fn get_through_http_proxy(port: u16) -> String {
    get_with_header(port, "")
}

fn get_with_header(port: u16, header: &str) -> String {
    get(port, "probe.test", header)
}

fn get(port: u16, host: &str, header: &str) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let request =
        format!("GET http://{host}/ HTTP/1.1\r\nHost: {host}\r\n{header}Connection: close\r\n\r\n");
    stream.write_all(request.as_bytes()).unwrap();
    let mut response = Vec::new();
    let _ = stream.read_to_end(&mut response);
    String::from_utf8_lossy(&response).into_owned()
}

/// Answer of a SOCKS5 server to a message.
fn socks_reply(stream: &mut TcpStream, message: &[u8]) -> [u8; 2] {
    let timeout = Some(Duration::from_secs(5));
    stream.set_read_timeout(timeout).unwrap();
    stream.write_all(message).unwrap();
    let mut reply = [0; 2];
    stream.read_exact(&mut reply).unwrap();
    reply
}

/// Address of this computer in its network, if it has one. Nothing is sent to the targets.
fn lan_address() -> Option<IpAddr> {
    ["192.0.2.1:9", "192.168.1.1:9", "10.0.0.1:9"]
        .into_iter()
        .find_map(|target| {
            let socket = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
            socket.connect(target).ok()?;
            let address = socket.local_addr().ok()?.ip();
            // The address of a VPN interface may not even be reachable from here
            let listener = TcpListener::bind("0.0.0.0:0").ok()?;
            reachable(address, listener.local_addr().ok()?.port()).then_some(address)
        })
}

/// Way and problem of the latest connection to `site`, as `v2rayr logs` shows it. Xray writes
/// the whole address of what comes in at the HTTP port.
fn last_visit(env: &Env, site: &str) -> (String, Value) {
    let json = env.ok(&["logs", "-n", "999", "--output", "json"]);
    let visits: Vec<Value> = serde_json::from_str(&json).unwrap();
    let is_same = |visit: &&Value| visit["site"].as_str().unwrap().contains(site);
    let visit = visits.iter().rev().find(is_same);
    let visit = visit.unwrap_or_else(|| panic!("{site} is not in {json}"));
    (
        visit["way"].as_str().unwrap().to_string(),
        visit["problem"].clone(),
    )
}

fn reachable(address: IpAddr, port: u16) -> bool {
    TcpStream::connect_timeout(&(address, port).into(), Duration::from_secs(1)).is_ok()
}

#[test]
#[ignore = "needs the cores"]
fn traffic_flows_through_real_servers() {
    let mut env = Env::new();
    let origin = start_origin();
    let ports: Vec<u16> = (0..13).map(|_| free_port()).collect();

    let pair = env.tool("sing-box", &["generate", "tls-keypair", "h.com"]);
    let certificate_start = pair.find("-----BEGIN CERTIFICATE").unwrap();
    std::fs::write(env.file("key.pem"), &pair[..certificate_start]).unwrap();
    std::fs::write(env.file("cert.pem"), &pair[certificate_start..]).unwrap();
    let (cert, key) = (env.file("cert.pem"), env.file("key.pem"));
    let hashes = env.tool("xray", &["tls", "hash", "--cert", path_str(&cert)]);
    let pin = hashes
        .split_whitespace()
        .find(|w| w.len() == 64)
        .unwrap()
        .to_string();
    let reality = env.tool("xray", &["x25519"]);
    let (private, public) = (
        value_of(&reality, "PrivateKey"),
        value_of(&reality, "PublicKey"),
    );
    let encryption = env.tool("xray", &["vlessenc"]);
    let (server_enc, client_enc) = (
        value_of(&encryption, "\"decryption\""),
        value_of(&encryption, "\"encryption\""),
    );

    let tls = json!({"certificates": [{"certificateFile": cert, "keyFile": key}]});
    let clients = json!([{"id": UUID}]);
    let vless = json!({"clients": clients, "decryption": "none"});
    let inbound = |port: u16, protocol: &str, settings: &Value, stream: Value| {
        json!({"listen": "127.0.0.1", "port": port, "protocol": protocol,
               "settings": settings, "streamSettings": stream})
    };
    let config = json!({
        "log": {"loglevel": "warning"},
        "inbounds": [
            inbound(ports[0], "vless", &vless, json!({"network": "ws", "wsSettings": {"path": "/ws"}})),
            inbound(ports[1], "vmess", &json!({"clients": clients}), json!({})),
            inbound(ports[2], "trojan", &json!({"clients": [{"password": "pass"}]}),
                json!({"security": "tls", "tlsSettings": tls})),
            inbound(ports[3], "shadowsocks",
                &json!({"method": "aes-256-gcm", "password": "pass", "network": "tcp,udp"}), json!({})),
            inbound(ports[4], "vless",
                &json!({"clients": [{"id": UUID, "flow": "xtls-rprx-vision"}], "decryption": "none"}),
                json!({"security": "reality", "realitySettings": {
                    "target": format!("127.0.0.1:{}", ports[2]), "serverNames": ["h.com"],
                    "privateKey": private, "shortIds": ["0123"]}})),
            inbound(ports[5], "vless", &vless, json!({"network": "xhttp", "xhttpSettings": {"path": "/x"}})),
            inbound(ports[6], "vless", &vless, json!({"network": "grpc", "grpcSettings": {"serviceName": "svc"}})),
            inbound(ports[7], "vless", &json!({"clients": clients, "decryption": server_enc}), json!({})),
            inbound(ports[8], "vless", &vless,
                json!({"network": "httpupgrade", "httpupgradeSettings": {"path": "/up"}})),
        ],
        "outbounds": [
            {"protocol": "freedom", "settings": {"firewall": [{"action": "allow"}]}},
            {"tag": "origin", "protocol": "freedom", "settings": {
                "redirect": format!("127.0.0.1:{}", origin), "firewall": [{"action": "allow"}]}}
        ],
        "routing": {"rules": [{"domain": ["full:probe.test"], "outboundTag": "origin"}]}
    });
    env.start_server("xray", config, &ports[..9]);

    let tls = json!({"enabled": true, "certificate_path": cert, "key_path": key});
    let quic_tls =
        json!({"enabled": true, "certificate_path": cert, "key_path": key, "alpn": ["h3"]});
    let config = json!({
        "log": {"level": "warn"},
        "inbounds": [
            {"type": "hysteria2", "listen": "127.0.0.1", "listen_port": ports[9],
             "users": [{"password": "pass"}], "tls": quic_tls,
             "obfs": {"type": "salamander", "password": "salt"}},
            {"type": "tuic", "listen": "127.0.0.1", "listen_port": ports[10],
             "users": [{"uuid": UUID, "password": "pass"}], "tls": quic_tls},
            {"type": "anytls", "listen": "127.0.0.1", "listen_port": ports[11],
             "users": [{"password": "pass"}], "tls": tls},
            {"type": "socks", "listen": "127.0.0.1", "listen_port": ports[12],
             "users": [{"username": "user", "password": "pass"}]},
        ],
        "outbounds": [{"type": "direct"}],
        "route": {"rules": [
            {"domain": ["probe.test"], "action": "route-options", "override_address": "127.0.0.1", "override_port": origin}
        ]}
    });
    env.start_server("sing-box", config, &ports[11..13]);

    let vmess = json!({"v": "2", "ps": "vmess", "add": "127.0.0.1", "port": ports[1], "id": UUID,
        "aid": 0, "scy": "auto", "net": "tcp", "type": "none", "tls": ""});
    let links = [
        format!("vless://{UUID}@127.0.0.1:{}?type=ws&path=/ws#ws", ports[0]),
        format!("vmess://{}", base64(vmess.to_string().as_bytes())),
        format!("trojan://pass@127.0.0.1:{}?security=tls&sni=h.com&pcs={pin}#trojan-pinned", ports[2]),
        format!("trojan://pass@127.0.0.1:{}?security=tls&sni=h.com&allowInsecure=1&alpn=h2#trojan-insecure", ports[2]),
        format!("ss://aes-256-gcm:pass@127.0.0.1:{}#ss", ports[3]),
        format!("vless://{UUID}@127.0.0.1:{}?security=reality&sni=h.com&pbk={public}&sid=0123&fp=chrome&flow=xtls-rprx-vision#reality", ports[4]),
        format!("vless://{UUID}@127.0.0.1:{}?type=xhttp&path=/x#xhttp", ports[5]),
        format!("vless://{UUID}@127.0.0.1:{}?type=grpc&serviceName=svc#grpc", ports[6]),
        format!("vless://{UUID}@127.0.0.1:{}?encryption={client_enc}#encryption", ports[7]),
        format!("vless://{UUID}@127.0.0.1:{}?type=httpupgrade&path=/up#httpupgrade", ports[8]),
        format!("hy2://pass@127.0.0.1:{}?sni=h.com&insecure=1&obfs=salamander&obfs-password=salt#hy2", ports[9]),
        format!("hy2://pass@127.0.0.1:{}?sni=h.com&insecure=1&pinSHA256={pin}&obfs=salamander&obfs-password=salt&mport={0}&up=50&down=100#hy2-pinned", ports[9]),
        format!("tuic://{UUID}:pass@127.0.0.1:{}?sni=h.com&allow_insecure=1&alpn=h3#tuic", ports[10]),
        format!("anytls://pass@127.0.0.1:{}?sni=h.com&insecure=1#anytls", ports[11]),
        format!("socks://{}@127.0.0.1:{}#socks", base64(b"user:pass"), ports[12]),
    ];
    let mut args = vec!["import"];
    args.extend(links.iter().map(String::as_str));
    env.ok(&args);
    env.ok(&["config", "set", "ping.http_ping_url", "custom"]);
    env.ok(&[
        "config",
        "set",
        "ping.http_ping_custom_url",
        "http://probe.test/",
    ]);
    env.ok(&["config", "set", "ping.http_ping_timeout_secs", "5"]);

    let broken = format!("vless://{UUID}@127.0.0.1:{}#broken", free_port());
    let wrong_pin = format!(
        "hy2://pass@127.0.0.1:{}?sni=h.com&insecure=1&pinSHA256={}&obfs=salamander&obfs-password=salt#broken-pin",
        ports[9],
        "ab".repeat(32)
    );
    env.ok(&["import", &broken, &wrong_pin]);

    // Every server on its preferred core, then everything that can run on sing-box
    for (core, fragment) in [("xray", "false"), ("singbox", "false"), ("xray", "true")] {
        env.ok(&["config", "set", "core.default_core", core]);
        env.ok(&["config", "set", "fragment.enabled", fragment]);
        env.ok(&["speed", "ping", "--real"]);
        let list: Value =
            serde_json::from_str(&env.ok(&["server", "list", "--output", "json"])).unwrap();
        let servers = list.as_array().unwrap();
        assert_eq!(servers.len(), links.len() + 2);
        for server in servers {
            let answered = server["latency"].is_u64();
            assert_eq!(
                answered,
                !server["remarks"].as_str().unwrap().starts_with("broken"),
                "{core}, fragment {fragment}: {}",
                server["remarks"]
            );
        }
    }
    env.ok(&["config", "set", "fragment.enabled", "false"]);

    // Download speed through a core of its own
    let url = "http://probe.test/";
    env.ok(&["speed", "test", "ws", "hy2", "broken", "--url", url]);
    let list: Value =
        serde_json::from_str(&env.ok(&["server", "list", "--output", "json"])).unwrap();
    for server in list.as_array().unwrap() {
        let measured = ["ws", "hy2"].contains(&server["remarks"].as_str().unwrap());
        assert_eq!(server["speed"].is_f64(), measured, "{}", server["remarks"]);
    }

    // Dead servers go, except the active one, a group, and what could not be tested
    env.ok(&["server", "select", "broken"]);
    env.ok(&["server", "group", "dead-group", "--members", "broken"]);
    env.ok(&["import", &format!("vless://{UUID}@127.0.0.1:1#full-config")]);
    env.ok(&[
        "server",
        "set",
        "full-config",
        "raw_xray",
        r#"{"outbounds":[]}"#,
    ]);
    let count = |env: &Env| {
        env.ok(&["server", "list", "--output", "plain"])
            .lines()
            .count()
    };
    let before = count(&env);
    let shown = env.ok(&["server", "prune", "--dry-run"]);
    assert!(shown.contains("broken-pin"), "{shown}");
    assert!(shown.contains("1 of"), "{shown}");
    let json = env.ok(&["server", "prune", "--dry-run", "--output", "json"]);
    let json: Value = serde_json::from_str(&json).unwrap();
    assert_eq!(json["removed"], 0, "{json}");
    assert!(json["dead"][0]["error"].is_string(), "{json}");
    let output = env.run(&["server", "prune"]);
    assert!(!output.status.success(), "removed without an answer");
    assert_eq!(count(&env), before);
    env.ok(&["server", "prune", "--yes"]);
    assert_eq!(count(&env), before - 1);
    env.ok(&["server", "rm", "dead-group", "full-config"]);

    // Full connections, including a fastest-server group and a chain
    let (socks, http) = (free_port().to_string(), free_port());
    env.ok(&["config", "set", "inbound.socks_port", &socks]);
    env.ok(&["config", "set", "inbound.http_port", &http.to_string()]);
    // Taken by another program, which must not stop a second connection either
    let stats = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let stats_port = stats.local_addr().unwrap().port().to_string();
    env.ok(&["config", "set", "core.stats_api_port", &stats_port]);
    env.ok(&["server", "group", "fastest", "--members", "broken,ws,ss"]);
    env.ok(&[
        "server",
        "group",
        "fastest-singbox",
        "--members",
        "hy2,tuic,broken",
    ]);
    env.ok(&["server", "set", "vmess", "via", "ss"]);
    env.ok(&["server", "set", "anytls", "via", "hy2"]);
    env.ok(&["server", "set", "hy2-pinned", "via", "ss"]);
    for (group, member, via, exit) in [
        ("three", "ws", "ss", "reality"),
        ("three-singbox", "tuic", "hy2", "ws"),
    ] {
        env.ok(&["server", "group", group, "--members", member]);
        env.ok(&["server", "set", group, "via", via]);
        env.ok(&["server", "set", group, "exit", exit]);
        let config = env.ok(&["server", "config", group]);
        assert!(config.contains("front-front-proxy"), "{config}");
    }
    // Every hop counts: with a dead one behind it, a good server does not work
    env.ok(&["server", "set", "ws", "exit", "broken"]);
    let result = text(&env.run(&["speed", "ping", "ws", "--real", "--output", "json"]));
    assert!(result.contains("\"delay_ms\": null"), "{result}");
    env.ok(&["server", "set", "ws", "exit", ""]);
    for server in [
        "reality",
        "vmess",
        "fastest",
        "hy2",
        "hy2-pinned",
        "anytls",
        "three",
        "three-singbox",
        "fastest-singbox",
    ] {
        env.ok(&["connect", server]);
        let started = Instant::now();
        // A group needs a moment to find a working member
        let mut response = get_through_http_proxy(http);
        while !response.ends_with("origin") && started.elapsed() < Duration::from_secs(15) {
            std::thread::sleep(Duration::from_millis(200));
            response = get_through_http_proxy(http);
        }
        assert!(response.ends_with("origin"), "{server}: {response}");
        let status: Value = serde_json::from_str(&env.ok(&["status", "--output", "json"])).unwrap();
        assert_eq!(status["connected"], true);
        assert_eq!(status["server"], server);
        assert_eq!(status["working"], true);
        let (way, problem) = last_visit(&env, "probe.test");
        assert_eq!((way.as_str(), problem), ("server", Value::Null), "{server}");
        // Both hops of a chain must have been used, not just the first
        if server == "vmess" {
            let config: Value =
                serde_json::from_str(&env.ok(&["server", "config", server])).unwrap();
            assert!(config.to_string().contains("dialerProxy"));
        }
    }

    let refused = env.run(&["server", "rm", "ws", "fastest-singbox"]);
    assert!(text(&refused).contains("is connected"), "{refused:?}");
    assert!(servers(&env).iter().any(|s| s["remarks"] == "ws"));

    let connected = env.ok(&["connect", "--fastest"]);
    assert!(connected.contains("The server works"), "{connected}");
    assert!(!connected.contains("'broken'"), "{connected}");
    assert!(get_through_http_proxy(http).ends_with("origin"));

    // LAN devices need the password, local programs do not
    let lan = free_port();
    env.ok(&["config", "set", "inbound.lan_port", &lan.to_string()]);
    env.ok(&["config", "set", "inbound.lan_password", "secret"]);
    for server in ["ws", "hy2"] {
        let connected = env.ok(&["connect", server, "--allow-lan"]);
        assert!(connected.contains(&format!("port {lan}")), "{connected}");
        let login = |user: &str| {
            let encoded = base64(user.as_bytes());
            get_with_header(lan, &format!("Proxy-Authorization: Basic {encoded}\r\n"))
        };
        assert!(get_through_http_proxy(http).ends_with("origin"));
        assert!(login("v2rayr:secret").ends_with("origin"), "{server}");
        for refused in [get_through_http_proxy(lan), login("v2rayr:wrong")] {
            assert!(refused.starts_with("HTTP/1.1 407"), "{server}: {refused}");
        }
        let socks = || TcpStream::connect(("127.0.0.1", lan)).unwrap();
        assert_eq!(socks_reply(&mut socks(), &[5, 1, 0]), [5, 255]);
        for (password, accepted) in [("secret", true), ("wrong!", false)] {
            let mut stream = socks();
            assert_eq!(socks_reply(&mut stream, &[5, 1, 2]), [5, 2]);
            let message = [b"\x01\x06v2rayr\x06", password.as_bytes()].concat();
            let [_, code] = socks_reply(&mut stream, &message);
            assert_eq!(code == 0, accepted, "{server}, {password}");
        }
        if let Some(address) = lan_address().filter(|a| !a.is_loopback()) {
            assert!(reachable(address, lan));
            assert!(!reachable(address, http));
        }
    }
    let taken = TcpListener::bind("0.0.0.0:0").unwrap();
    let port = taken.local_addr().unwrap().port().to_string();
    env.ok(&["config", "set", "inbound.lan_port", &port]);
    let output = env.run(&["connect", "ws", "--allow-lan"]);
    assert!(text(&output).contains("already used"), "{}", text(&output));
    // and the connection from before survives
    assert!(get_through_http_proxy(http).ends_with("origin"));
    drop(taken);
    env.ok(&["config", "set", "inbound.lan_password", ""]);
    let output = env.run(&["connect", "ws", "--allow-lan"]);
    assert!(output.status.success());
    assert!(text(&output).contains("Warning: Everyone in your network"));

    // The monitor brings a killed core back, unless the user disconnected
    env.ok(&["connect", "ws"]);
    let pid = |env: &Env| {
        let json = env.ok(&["status", "--output", "json"]);
        serde_json::from_str::<Value>(&json).unwrap()["pid"].as_u64()
    };
    let before = pid(&env).unwrap();
    kill(before);
    let started = Instant::now();
    while pid(&env).is_none_or(|p| p == before) || TcpStream::connect(("127.0.0.1", http)).is_err()
    {
        assert!(started.elapsed() < Duration::from_secs(15), "not restarted");
        std::thread::sleep(Duration::from_millis(300));
    }
    assert!(get_through_http_proxy(http).ends_with("origin"));

    // The core runs, but its server is dead
    let output = env.run(&["connect", "broken", "--output", "json"]);
    assert_eq!(output.status.code(), Some(4), "{}", text(&output));
    let status: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(status["state"], "no_traffic");
    assert_eq!(status["reconnect_needed"], false);
    env.ok(&["config", "set", "routing.mode", "global"]);
    let output = env.run(&["status", "--check"]);
    assert_eq!(output.status.code(), Some(4), "{}", text(&output));
    let status: Value = serde_json::from_str(&env.ok(&["status", "--output", "json"])).unwrap();
    assert_eq!(status["reconnect_needed"], true);
    assert_eq!(status["route_mode"], "rule");
    assert_eq!(status["connected"], true);
    assert_eq!(status["working"], false);
    let started = Instant::now();
    let mut stream = TcpStream::connect(("127.0.0.1", http)).unwrap();
    let timeout = Some(Duration::from_secs(10));
    stream.set_read_timeout(timeout).unwrap();
    let request = b"CONNECT site.test:443 HTTP/1.1\r\nHost: site.test:443\r\n\r\n";
    stream.write_all(request).unwrap();
    // The core says yes first, and hangs up once the server refused
    let _ = stream.read_to_string(&mut String::new());
    while last_visit(&env, "site.test").1 != "refused" {
        assert!(
            started.elapsed() < Duration::from_secs(15),
            "no failure logged"
        );
        std::thread::sleep(Duration::from_millis(300));
    }

    // The monitor finds a server that works, on the ports of this connection
    env.ok(&["config", "set", "general.auto_switch", "true"]);
    let started = Instant::now();
    let status = loop {
        let json = env.ok(&["status", "--output", "json"]);
        let status: Value = serde_json::from_str(&json).unwrap();
        if status["server"] != "broken" && status["working"] == true {
            break status;
        }
        assert!(started.elapsed() < Duration::from_secs(60), "{status}");
        std::thread::sleep(Duration::from_millis(500));
    };
    assert!(get_through_http_proxy(http).ends_with("origin"));
    assert_eq!(status["http_port"], http);
    let listed = servers(&env);
    let broken = listed.iter().find(|s| s["remarks"] == "broken").unwrap();
    assert_eq!(broken["test_failed"], true, "{broken}");
    assert!(broken["latency"].is_null(), "{broken}");

    assert!(env.ok(&["disconnect"]).contains("Disconnected"));
    assert!(env.ok(&["status"]).contains("Disconnected"));
    assert!(TcpStream::connect(("127.0.0.1", http)).is_err());

    // A core that dies right away must be reported, not announced as connected
    let blocker = TcpListener::bind(("127.0.0.1", http)).unwrap();
    let output = env.run(&["connect", "ws"]);
    assert!(!output.status.success());
    assert!(text(&output).contains("already used"), "{}", text(&output));
    drop(blocker);
}

/// Passes connections on to `target` until `silent` is set. Then it accepts and says nothing.
fn start_relay(target: u16, silent: Arc<AtomicBool>) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let mut held = Vec::new();
        for client in listener.incoming().flatten() {
            if silent.load(Ordering::Relaxed) {
                held.push(client);
                continue;
            }
            let server = TcpStream::connect(("127.0.0.1", target)).unwrap();
            for (mut from, mut to) in [
                (client.try_clone().unwrap(), server.try_clone().unwrap()),
                (server, client),
            ] {
                std::thread::spawn(move || {
                    let _ = std::io::copy(&mut from, &mut to);
                    let _ = to.shutdown(std::net::Shutdown::Both);
                });
            }
        }
    });
    port
}

/// One Xray server with a fast and a slow entrance. Returns their ports.
fn start_fast_and_slow(env: &mut Env) -> [u16; 2] {
    let ports = [free_port(), free_port()];
    let origins = [
        start_origin(),
        start_slow_origin(Duration::from_millis(400)),
    ];
    let entrance = |i: usize| {
        json!({"tag": format!("in{i}"), "listen": "127.0.0.1", "port": ports[i], "protocol": "vless",
               "settings": {"clients": [{"id": UUID}], "decryption": "none"}})
    };
    let exit = |i: usize| {
        json!({"tag": format!("out{i}"), "protocol": "freedom", "settings": {
            "redirect": format!("127.0.0.1:{}", origins[i]), "firewall": [{"action": "allow"}]}})
    };
    let rule =
        |i: usize| json!({"inboundTag": [format!("in{i}")], "outboundTag": format!("out{i}")});
    let config = json!({
        "log": {"loglevel": "warning"},
        "inbounds": [entrance(0), entrance(1)],
        "outbounds": [exit(0), exit(1)],
        "routing": {"rules": [rule(0), rule(1)]}
    });
    env.start_server("xray", config, &ports);
    env.ok(&["config", "set", "ping.http_ping_url", "custom"]);
    let url = "http://probe.test/";
    env.ok(&["config", "set", "ping.http_ping_custom_url", url]);
    env.ok(&["config", "set", "ping.http_ping_timeout_secs", "5"]);
    ports
}

fn import(env: &Env, servers: impl Iterator<Item = (u16, String)>) {
    // The import skips servers that only differ in their name
    let link = |(port, name)| format!("vless://{UUID}@127.0.0.1:{port}?sni={name}#{name}\n");
    let file = env.file("links.txt");
    std::fs::write(&file, servers.map(link).collect::<String>()).unwrap();
    env.ok(&["import", "--file", path_str(&file)]);
}

fn servers(env: &Env) -> Vec<Value> {
    serde_json::from_str(&env.ok(&["server", "list", "--output", "json"])).unwrap()
}

/// Config files and processes of server tests that have not been cleaned up.
fn leftovers(env: &Env) -> Vec<String> {
    let files = std::fs::read_dir(env.dir.path()).unwrap().flatten();
    let mut found: Vec<String> = files
        .map(|f| f.file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with("probe-"))
        .collect();
    if cfg!(unix) {
        let output = Command::new("ps").args(["-axww", "-o", "command"]).output();
        let probe = format!("{}/probe-", env.dir.path().display());
        let list = String::from_utf8_lossy(&output.unwrap().stdout).into_owned();
        found.extend(list.lines().filter(|l| l.contains(&probe)).map(Into::into));
    }
    found
}

#[test]
#[ignore = "needs the cores"]
fn many_servers_get_their_own_results() {
    let mut env = Env::new();
    let [fast, slow] = start_fast_and_slow(&mut env);
    // Not a free port, the tests could get that one
    let refused = 1;
    let kinds = [("fast", fast), ("slow", slow), ("dead", refused)];
    // More than one batch, so that two cores test at the same time
    let mixed = (0..240).map(|i| (kinds[i % 3].1, format!("{}-{i}", kinds[i % 3].0)));
    import(&env, mixed);
    // The core does not start with this one, so its batch is split until it is alone
    let rejected = format!(
        "vless://{UUID}@127.0.0.1:{fast}?security=reality&sni=h.com&pbk=wrong&sid=01&fp=chrome#rejected"
    );
    env.ok(&["import", &rejected]);
    assert_eq!(servers(&env).len(), 241);

    for round in 0..5 {
        let output = env.ok(&["speed", "ping", "--real"]);
        for server in servers(&env) {
            let name = server["remarks"].as_str().unwrap();
            let delay = server["latency"].as_u64();
            let is_right = match name.split('-').next().unwrap() {
                // A test that reached the wrong server would show here
                "slow" => delay.is_some_and(|d| d >= 400),
                "fast" => delay.is_some(),
                _ => delay.is_none(),
            };
            let line = output.lines().find(|l| l.contains(name));
            assert!(is_right, "round {round}, {name}: {delay:?}, {line:?}");
        }
        assert_eq!(leftovers(&env), Vec::<String>::new());
    }
    let average = |kind: &str| {
        let list = servers(&env);
        let delays = list.iter().filter(|s| {
            let name = s["remarks"].as_str().unwrap();
            name.starts_with(kind)
        });
        let delays: Vec<u64> = delays.filter_map(|s| s["latency"].as_u64()).collect();
        delays.iter().sum::<u64>() / delays.len() as u64
    };
    assert!(average("fast") + 200 < average("slow"));

    let output = env.ok(&["server", "prune", "--yes"]);
    let left = servers(&env);
    let is_dead = |s: &&Value| s["remarks"].as_str().unwrap().starts_with("dead");
    // The active server always stays
    assert!(left.iter().filter(is_dead).count() <= 1, "{output}");
    assert!(left.len() >= 161, "{}", left.len());

    #[cfg(unix)]
    for millis in [20, 60, 120, 200, 300, 450, 700, 1000] {
        let mut test = Command::new(env!("CARGO_BIN_EXE_v2rayr"))
            .args(["speed", "ping", "--real"])
            .env("V2RAYR_CONFIG_DIR", env.dir.path())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        std::thread::sleep(Duration::from_millis(millis));
        let pid = test.id().to_string();
        let _ = Command::new("kill").args(["-s", "INT", &pid]).status();
        test.wait().unwrap();
        let left = leftovers(&env);
        assert!(left.is_empty(), "stopped after {millis} ms: {left:?}");
    }
}

#[test]
#[ignore = "needs the cores"]
fn silent_servers_cost_little_time() {
    let mut env = Env::new();
    let [fast, _] = start_fast_and_slow(&mut env);
    let (socks, http) = (free_port().to_string(), free_port());
    env.ok(&["config", "set", "inbound.socks_port", &socks]);
    env.ok(&["config", "set", "inbound.http_port", &http.to_string()]);
    let stats = free_port().to_string();
    env.ok(&["config", "set", "core.stats_api_port", &stats]);

    let is_silent = Arc::new(AtomicBool::new(false));
    let relay = start_relay(fast, is_silent.clone());
    let silent = start_relay(fast, Arc::new(AtomicBool::new(true)));
    import(&env, [(relay, "first".to_string())].into_iter());
    env.ok(&["speed", "ping", "--real"]);
    import(&env, (0..60).map(|i| (silent, format!("silent-{i}"))));
    import(&env, [(fast, "second".to_string())].into_iter());

    let started = Instant::now();
    env.ok(&["connect", "--fastest"]);
    let needed = started.elapsed();
    assert!(needed < Duration::from_secs(15), "{needed:?}");

    let mut watch = env.command(&["status", "--watch", "--output", "json"]);
    let mut watch = watch.stdout(Stdio::piped()).spawn().unwrap();
    let lines = BufReader::new(watch.stdout.take().unwrap()).lines().take(2);
    for line in lines {
        let status: Value = serde_json::from_str(&line.unwrap()).unwrap();
        assert_eq!(status["state"], "connected", "{status}");
        assert!(status["downloaded_bytes"].is_u64(), "{status}");
    }
    watch.kill().unwrap();
    watch.wait().unwrap();

    env.ok(&["config", "set", "general.auto_switch", "true"]);
    env.ok(&["connect", "first"]);
    let state = |env: &Env| -> Value {
        serde_json::from_str(&env.ok(&["status", "--output", "json"])).unwrap()
    };
    assert_eq!(state(&env)["server"], "first");
    let started = Instant::now();
    while env.file("health.json").metadata().is_err() {
        assert!(started.elapsed() < Duration::from_secs(20), "never tested");
        std::thread::sleep(Duration::from_millis(200));
    }
    is_silent.store(true, Ordering::Relaxed);
    let died = Instant::now();
    wait_for_server(&env, http, "second");
    // One lost answer must not be enough
    assert!(died.elapsed() > Duration::from_secs(10));
    assert!(get_through_http_proxy(http).ends_with("origin"));
}

/// Waits until the monitor uses this server, while somebody opens sites all the time.
fn wait_for_server(env: &Env, http: u16, name: &str) -> Value {
    let started = Instant::now();
    loop {
        let json = env.ok(&["status", "--output", "json"]);
        let status: Value = serde_json::from_str(&json).unwrap();
        if status["server"] == name && status["working"] == true {
            return status;
        }
        assert!(started.elapsed() < Duration::from_secs(100), "{status}");
        use_connection(http);
        std::thread::sleep(Duration::from_secs(1));
    }
}

/// The monitor looks less often at a connection that nobody uses.
fn use_connection(http: u16) {
    let request = b"GET http://probe.test/ HTTP/1.1\r\nHost: probe.test\r\n\r\n";
    let _ = TcpStream::connect(("127.0.0.1", http)).map(|mut s| s.write_all(request));
}

/// Three servers in their order, of which the first two can be made silent, and a fourth one
/// that nobody chose. Returns the HTTP port and the switches.
fn start_chosen(env: &mut Env) -> (u16, [Arc<AtomicBool>; 2]) {
    let [fast, slow] = start_fast_and_slow(env);
    let (socks, http) = (free_port().to_string(), free_port());
    env.ok(&["config", "set", "inbound.socks_port", &socks]);
    env.ok(&["config", "set", "inbound.http_port", &http.to_string()]);
    let stats = free_port().to_string();
    env.ok(&["config", "set", "core.stats_api_port", &stats]);

    let silent = [(); 2].map(|()| Arc::new(AtomicBool::new(false)));
    let first = start_relay(fast, silent[0].clone());
    // The one behind it is faster, but the user wants this one before it
    let second = start_relay(slow, silent[1].clone());
    let third = start_relay(fast, Default::default());
    let servers = [(first, "first"), (second, "second"), (third, "third")];
    let servers = servers.into_iter().chain([(fast, "not-chosen")]);
    import(env, servers.map(|(port, name)| (port, name.to_string())));
    (http, silent)
}

#[test]
#[ignore = "needs the cores"]
fn the_chosen_servers_take_over_in_their_order() {
    let mut env = Env::new();
    let (http, silent) = start_chosen(&mut env);
    env.ok(&["connect", "first"]);
    let chosen = env.ok(&["fallback", "set", "second", "third"]);
    assert!(!chosen.contains("reconnect"), "used at once: {chosen}");
    let status = wait_for_server(&env, http, "first");
    assert!(status["instead_of"].is_null(), "{status}");

    silent[0].store(true, Ordering::Relaxed);
    let status = wait_for_server(&env, http, "second");
    assert_eq!(status["instead_of"], "first", "{status}");
    assert_eq!(status["reconnect_needed"], false, "{status}");
    assert!(get_through_http_proxy(http).ends_with("origin"));
    let shown = env.ok(&["status"]);
    assert!(shown.contains("If down: first, then third"), "{shown}");
    let check_order = || {
        let json = env.ok(&["fallback", "--output", "json"]);
        let order: Value = serde_json::from_str(&json).unwrap();
        let names = [0, 1, 2].map(|i| order["servers"][i]["name"].as_str().unwrap());
        assert_eq!(names, ["first", "second", "third"], "the order stays");
        assert_eq!(order["servers"][1]["in_use"], true, "{order}");
    };
    check_order();

    // A changed setting does not go back to a server that may still be down
    env.ok(&["config", "set", "inbound.sniffing", "false"]);
    env.ok(&["reconnect"]);
    let status = wait_for_server(&env, http, "second");
    assert_eq!(status["instead_of"], "first", "{status}");

    // Nor does it become the 1st one while this is off
    env.ok(&["fallback", "off"]);
    env.ok(&["reconnect"]);
    env.ok(&["fallback", "on"]);
    check_order();
}

#[test]
#[ignore = "needs the cores"]
fn a_server_is_tried_again_after_it_could_not_be_used() {
    let mut env = Env::new();
    let (http, silent) = start_chosen(&mut env);
    env.ok(&["routing", "create", "Mine"]);
    env.ok(&["routing", "set", "Mine"]);
    env.ok(&["fallback", "set", "second"]);
    env.ok(&["connect", "first"]);
    let health = || std::fs::read_to_string(env.file("health.json")).unwrap_or_default();

    // Without its route, no connection can be made
    let (route, hidden) = (env.file("routing_rulesets.json"), env.file("hidden.json"));
    std::fs::rename(&route, &hidden).unwrap();
    silent[0].store(true, Ordering::Relaxed);
    let log = || std::fs::read_to_string(env.file("logs/app.log")).unwrap();
    let started = Instant::now();
    while !log().contains("Failed to switch to 'second'") {
        assert!(started.elapsed() < Duration::from_secs(100), "{}", log());
        use_connection(http);
        std::thread::sleep(Duration::from_millis(500));
    }
    std::fs::rename(&hidden, &route).unwrap();
    wait_for_server(&env, http, "second");

    // The first delay is that of the test, but the connection is soon asked itself
    let (started, first) = (Instant::now(), health());
    while health() == first {
        assert!(started.elapsed() < Duration::from_secs(15), "{first}");
        std::thread::sleep(Duration::from_millis(200));
    }
}

#[test]
#[ignore = "needs the cores"]
fn the_first_server_comes_before_the_others_again() {
    let mut env = Env::new();
    let (http, silent) = start_chosen(&mut env);
    env.ok(&["fallback", "set", "second", "third"]);
    silent[0].store(true, Ordering::Relaxed);
    let connected = env.ok(&["connect", "first"]);
    let expected = "Connected to 'second' instead of 'first'";
    assert!(connected.contains(expected), "{connected}");

    silent[0].store(false, Ordering::Relaxed);
    silent[1].store(true, Ordering::Relaxed);
    let status = wait_for_server(&env, http, "first");
    assert!(status["instead_of"].is_null(), "{status}");
    assert!(get_through_http_proxy(http).ends_with("origin"));
}

#[test]
#[ignore = "needs the cores"]
fn servers_that_are_down_from_the_start_are_left_out() {
    let mut env = Env::new();
    let (http, silent) = start_chosen(&mut env);
    env.ok(&["fallback", "set", "second", "third"]);
    for is_silent in &silent {
        is_silent.store(true, Ordering::Relaxed);
    }
    let connected = env.ok(&["connect", "first"]);
    assert!(
        connected.contains("If down: second, then third"),
        "{connected}"
    );
    let expected = "Connected to 'third' instead of 'first'";
    assert!(connected.contains(expected), "{connected}");
    assert!(get_through_http_proxy(http).ends_with("origin"));

    // Connecting by hand asks for the 1st one
    silent[0].store(false, Ordering::Relaxed);
    env.ok(&["connect"]);
    let status = wait_for_server(&env, http, "first");
    assert!(status["instead_of"].is_null(), "{status}");
}

#[test]
#[ignore = "needs the cores"]
fn connecting_ends_once_no_server_answers() {
    let mut env = Env::new();
    let (_, silent) = start_chosen(&mut env);
    env.ok(&["fallback", "set", "second"]);
    for is_silent in &silent {
        is_silent.store(true, Ordering::Relaxed);
    }
    let started = Instant::now();
    let output = env.run(&["connect", "first"]);
    let needed = started.elapsed();
    let shown = text(&output);
    assert_eq!(output.status.code(), Some(4), "{shown}");
    assert!(shown.contains("Trying your other servers"), "{shown}");
    assert!(
        needed < Duration::from_secs(50),
        "waited in vain: {needed:?}"
    );
}

#[test]
#[ignore = "needs the cores"]
fn a_core_that_keeps_stopping_moves_to_the_next_server() {
    let mut env = Env::new();
    let (http, _) = start_chosen(&mut env);
    env.ok(&["fallback", "set", "second"]);
    env.ok(&["connect", "first"]);
    let kill_until = |server: &str, is_over: fn(&Value) -> bool| -> Value {
        let started = Instant::now();
        let mut killed = Vec::new();
        loop {
            let json = env.ok(&["status", "--output", "json"]);
            let status: Value = serde_json::from_str(&json).unwrap();
            if is_over(&status) {
                assert!(killed.len() > 1, "it is started again at first");
                return status;
            }
            assert!(started.elapsed() < Duration::from_secs(60), "{status}");
            let pid = status["pid"].as_u64();
            let pid = pid.filter(|pid| status["server"] == server && !killed.contains(pid));
            if let Some(pid) = pid {
                kill(pid);
                killed.push(pid);
            }
            std::thread::sleep(Duration::from_millis(300));
        }
    };
    let status = kill_until("first", |status| {
        status["server"] == "second" && status["working"] == true
    });
    assert_eq!(status["instead_of"], "first", "{status}");
    assert!(get_through_http_proxy(http).ends_with("origin"));

    kill(status["pid"].as_u64().unwrap());
    let status: Value = serde_json::from_str(&env.ok(&["status", "--output", "json"])).unwrap();
    assert_eq!(status["state"], "restarting", "{status}");
    assert_eq!(status["server"], "second", "{status}");
    assert_eq!(status["instead_of"], "first", "{status}");

    // The first one is not asked again, or this would never end
    let status = kill_until("second", |status| status["monitored"] == false);
    assert_eq!(status["connected"], false, "{status}");
    assert_eq!(status["last_error"]["code"], "core_stopped", "{status}");
}

#[test]
#[ignore = "needs the cores"]
fn traffic_is_kept_for_every_server() {
    let mut env = Env::new();
    let [fast, slow] = start_fast_and_slow(&mut env);
    let (socks, http) = (free_port().to_string(), free_port());
    env.ok(&["config", "set", "inbound.socks_port", &socks]);
    env.ok(&["config", "set", "inbound.http_port", &http.to_string()]);
    let stats = free_port().to_string();
    env.ok(&["config", "set", "core.stats_api_port", &stats]);
    import(
        &env,
        [(slow, "slow".to_string()), (fast, "fast".to_string())].into_iter(),
    );
    env.ok(&["server", "group", "both", "--members", "slow,fast"]);
    let downloaded = |name: &str| -> u64 {
        let server: Value =
            serde_json::from_str(&env.ok(&["server", "show", name, "--output", "json"])).unwrap();
        assert_eq!(
            server["traffic"]["down_today"],
            server["traffic"]["down_total"]
        );
        server["traffic"]["down_total"].as_u64().unwrap()
    };

    for (core, connect_to) in [
        ("xray", "fast"),
        ("singbox", "fast"),
        ("xray", "both"),
        ("singbox", "both"),
    ] {
        env.ok(&["config", "set", "core.default_core", core]);
        let before = downloaded("fast");
        env.ok(&["connect", connect_to]);
        let started = Instant::now();
        let mut answers = 0;
        while answers < 5 {
            assert!(
                started.elapsed() < Duration::from_secs(20),
                "{core}, {connect_to}"
            );
            // A group begins with its first server and then finds the fastest
            match get_through_http_proxy(http).ends_with("origin") {
                true => answers += 1,
                false => answers = 0,
            }
            std::thread::sleep(Duration::from_millis(300));
        }
        env.ok(&["disconnect"]);
        // Windows cannot ask the monitor to save before it ends
        if cfg!(unix) {
            assert!(downloaded("fast") > before, "{core}, {connect_to}");
        }
    }
}

/// All of them are taken when it looks for free ones, but the old core gives them back.
#[test]
#[ignore = "needs the cores"]
fn a_reconnect_can_use_any_port_of_the_old_connection() {
    let mut env = Env::new();
    let [server, _] = start_fast_and_slow(&mut env);
    import(&env, [(server, "one".to_string())].into_iter());
    let set = |key: &str, port: u16| env.ok(&["config", "set", key, &port.to_string()]);
    let session = || -> Value {
        serde_json::from_slice(&std::fs::read(env.file("session.json")).unwrap()).unwrap()
    };
    let http = free_port();
    set("inbound.socks_port", free_port());
    set("inbound.http_port", http);
    set("core.stats_api_port", free_port());
    env.ok(&["connect", "one"]);
    let tests = session()["config"]["inbound"]["check_port"].as_u64();
    let tests = u16::try_from(tests.unwrap()).unwrap();

    set("inbound.http_port", tests);
    set("core.stats_api_port", http);
    env.ok(&["reconnect"]);
    assert!(get_through_http_proxy(tests).ends_with("origin"));
    assert_eq!(session()["stats_port"], http, "traffic is not counted");
    env.ok(&["disconnect"]);
}

/// Programs, inbounds and what happens to the rest, with a site that only the server knows.
#[test]
#[ignore = "needs the cores"]
fn routes_follow_their_settings() {
    let mut env = Env::new();
    let [fast, slow] = start_fast_and_slow(&mut env);
    let (socks, http) = (free_port().to_string(), free_port());
    env.ok(&["config", "set", "inbound.socks_port", &socks]);
    env.ok(&["config", "set", "inbound.http_port", &http.to_string()]);
    let stats = free_port().to_string();
    env.ok(&["config", "set", "core.stats_api_port", &stats]);
    let servers = [(fast, "one"), (slow, "two"), (free_port(), "dead")];
    import(
        &env,
        servers
            .map(|(port, name)| (port, name.to_string()))
            .into_iter(),
    );
    env.ok(&["server", "group", "both", "--members", "one,two"]);

    let program = std::env::current_exe().unwrap();
    let folder = format!("{}/", path_str(program.parent().unwrap()));
    let name = path_str(Path::new(program.file_name().unwrap()));
    env.ok(&["routing", "create", "Mine", "--final", "block"]);
    env.ok(&["routing", "set", "Mine"]);
    let add = ["routing", "rule-add", "--outbound", "proxy"];
    env.ok(&[&add[..], &["--process", "nobody"]].concat());
    for core in ["xray", "singbox"] {
        env.ok(&["config", "set", "core.default_core", core]);
        for (condition, value, answers) in [
            ("--process", "nobody", false),
            ("--process", name, true),
            ("--process", path_str(&program), true),
            ("--process", &folder, true),
            ("--inbound", "socks,lan", false),
            ("--inbound", "http", true),
        ] {
            let edit = [
                "routing",
                "rule-edit",
                "0",
                "--process",
                "",
                "--inbound",
                "",
            ];
            let other = match condition {
                "--process" => [&edit[..3], &[condition, value, "--inbound", ""]].concat(),
                _ => [&edit[..5], &[condition, value]].concat(),
            };
            env.ok(&other);
            // Most of these rules block the test page, but this asks whether the server works
            env.ok(&["connect", "one"]);
            let response = get_through_http_proxy(http);
            assert_eq!(
                response.ends_with("origin"),
                answers,
                "{core} {condition} {value}: {response}"
            );
        }
        // Without a rule, all of it follows the last word, in groups too
        env.ok(&["routing", "rule-disable", "0"]);
        for (last, server, answers) in [
            ("proxy", "one", true),
            ("direct", "one", false),
            ("block", "both", false),
        ] {
            env.ok(&["routing", "edit", "Mine", "--final", last]);
            env.ok(&["connect", server]);
            let response = get_through_http_proxy(http);
            assert_eq!(
                response.ends_with("origin"),
                answers,
                "{core} {last}: {response}"
            );
        }
        // A test page that opens directly must not hide that the server is dead
        env.ok(&["routing", "edit", "Mine", "--final", "direct"]);
        let url = "ping.http_ping_custom_url";
        let page = format!("127.0.0.1:{}", start_origin());
        env.ok(&["config", "set", url, &format!("http://{page}/")]);
        let output = env.run(&["connect", "dead"]);
        assert_eq!(output.status.code(), Some(4), "{core}: {}", text(&output));
        assert!(get(http, &page, "").ends_with("origin"), "{core}");
        env.ok(&["config", "set", url, "http://probe.test/"]);
        env.ok(&["routing", "rule-enable", "0"]);
    }
}

/// The tunnel needs administrator rights, so its rules are tried behind an ordinary port.
/// Without a rule for programs, the last word sends everything directly.
#[test]
#[ignore = "needs the cores"]
fn tunnel_follows_rules_for_programs() {
    let mut env = Env::new();
    let [fast, slow] = start_fast_and_slow(&mut env);
    let names = [(fast, "one".to_string()), (slow, "two".to_string())];
    import(&env, names.into_iter());
    env.ok(&["server", "group", "both", "--members", "one,two"]);
    env.ok(&[
        "config",
        "set",
        "inbound.http_port",
        &free_port().to_string(),
    ]);
    env.ok(&["config", "set", "general.tun_mode", "true"]);
    let program = std::env::current_exe().unwrap();
    let name = path_str(Path::new(program.file_name().unwrap()));
    env.ok(&["routing", "create", "Mine", "--final", "direct"]);
    env.ok(&["routing", "set", "Mine"]);
    let add = ["routing", "rule-add", "--outbound", "proxy"];
    env.ok(&[&add[..], &["--process", "nobody"]].concat());
    for core in ["xray", "sing-box"] {
        let default_core = core.replace('-', "");
        env.ok(&["config", "set", "core.default_core", &default_core]);
        for (process, outbound, server, answers) in [
            ("nobody", "proxy", "one", false),
            (name, "proxy", "one", true),
            (name, "proxy", "both", true),
            (name, "two", "one", true),
            (name, "both", "one", true),
            (name, "block", "one", false),
        ] {
            let [socks, tunnel] = [free_port(), free_port()];
            env.ok(&["config", "set", "inbound.socks_port", &socks.to_string()]);
            let edit = ["routing", "rule-edit", "0", "--process", process];
            env.ok(&[&edit[..], &["--outbound", outbound]].concat());
            let config = |more: &[&str]| -> Value {
                let args = [&["server", "config", server], more].concat();
                serde_json::from_str(&env.ok(&args)).unwrap()
            };
            let (main, mut tun) = (config(&[]), config(&["--tun"]));
            tun["inbounds"] = json!([{"type": "http", "tag": "tun-in",
                "listen": "127.0.0.1", "listen_port": tunnel}]);
            tun["route"]["auto_detect_interface"] = json!(false);
            let running = env.servers.len();
            env.start_server("sing-box", tun, &[tunnel]);
            env.start_server(core, main, &[socks]);
            let response = get_through_http_proxy(tunnel);
            assert_eq!(
                response.ends_with("origin"),
                answers,
                "{core} {process} {outbound} {server}: {response}"
            );
            for mut server in env.servers.drain(running..) {
                let _ = server.kill();
                let _ = server.wait();
            }
        }
    }
}

/// A server or a group in a rule, and as the last word, beside the connected server.
#[test]
#[ignore = "needs the cores"]
fn rules_can_name_a_server() {
    let mut env = Env::new();
    let [fast, slow] = start_fast_and_slow(&mut env);
    let http = free_port();
    env.ok(&[
        "config",
        "set",
        "inbound.socks_port",
        &free_port().to_string(),
    ]);
    env.ok(&["config", "set", "inbound.http_port", &http.to_string()]);
    env.ok(&[
        "config",
        "set",
        "core.stats_api_port",
        &free_port().to_string(),
    ]);
    let names = [(fast, "one".to_string()), (slow, "two".to_string())];
    import(&env, names.into_iter());
    env.ok(&["server", "group", "both", "--members", "one,two"]);
    env.ok(&["routing", "create", "Mine"]);
    env.ok(&["routing", "set", "Mine"]);
    let add = ["routing", "rule-add", "--outbound", "two"];
    env.ok(&[&add[..], &["--domain", "full:probe.test"]].concat());

    for core in ["xray", "singbox"] {
        env.ok(&["config", "set", "core.default_core", core]);
        for (rule, last, server, ways) in [
            ("two", "proxy", "one", &["two"][..]),
            ("proxy", "two", "one", &["server"]),
            ("both", "block", "one", &["both"]),
            ("two", "proxy", "both", &["two"]),
            ("two", "proxy", "two", &["server"]),
        ] {
            env.ok(&["routing", "rule-edit", "0", "--outbound", rule]);
            env.ok(&["routing", "edit", "Mine", "--final", last]);
            env.ok(&["connect", server]);
            let response = get_through_http_proxy(http);
            assert!(response.ends_with("origin"), "{core} {rule}: {response}");
            let (way, _) = last_visit(&env, "probe.test");
            assert!(ways.contains(&way.as_str()), "{core} {rule}: {way}");
        }
        env.ok(&["routing", "rule-disable", "0"]);
        env.ok(&["routing", "edit", "Mine", "--final", "two"]);
        env.ok(&["connect", "one"]);
        assert!(get_through_http_proxy(http).ends_with("origin"));
        assert_eq!(last_visit(&env, "probe.test").0, "two", "{core}");
        env.ok(&["routing", "rule-enable", "0"]);
    }

    // Without the server, its traffic takes the usual way and the user is told
    env.ok(&["routing", "rule-edit", "0", "--outbound", "two"]);
    env.ok(&["server", "rm", "two"]);
    let connected = text(&env.run(&["connect", "one"]));
    assert!(connected.contains("no longer exists"), "{connected}");
    assert!(get_through_http_proxy(http).ends_with("origin"));
}

/// Rules only for DNS choose the resolver, and those only for routing leave it alone.
#[test]
#[ignore = "needs the cores"]
fn names_are_looked_up_where_the_rules_say() {
    let mut env = Env::new();
    let [fast, _] = start_fast_and_slow(&mut env);
    let http = free_port();
    env.ok(&[
        "config",
        "set",
        "inbound.socks_port",
        &free_port().to_string(),
    ]);
    env.ok(&["config", "set", "inbound.http_port", &http.to_string()]);
    env.ok(&[
        "config",
        "set",
        "core.stats_api_port",
        &free_port().to_string(),
    ]);
    env.ok(&["config", "set", "ping.http_ping_timeout_secs", "1"]);
    import(&env, [(fast, "one".to_string())].into_iter());

    // Never answers, being asked is enough. Whatever reaches the remote one went to the server.
    let resolver = TcpListener::bind("127.0.0.1:0").unwrap();
    resolver.set_nonblocking(true).unwrap();
    let address = format!("tcp://{}", resolver.local_addr().unwrap());
    env.ok(&["config", "set", "dns.direct_dns", &address]);
    env.ok(&["config", "set", "dns.remote_dns", "tcp://192.0.2.1"]);

    env.ok(&[
        "routing",
        "create",
        "Mine",
        "--domain-strategy",
        "IPOnDemand",
    ]);
    env.ok(&["routing", "set", "Mine"]);
    let add = ["routing", "rule-add", "--outbound", "direct"];
    // First, so that every name is looked up
    env.ok(&[&add[..], &["--ip", "198.51.100.1"]].concat());
    env.ok(&[
        &add[..],
        &["--domain", "full:probe.test", "--use-for", "dns"],
    ]
    .concat());
    for core in ["xray", "singbox"] {
        env.ok(&["config", "set", "core.default_core", core]);
        for (use_for, last, asked) in [
            ("dns", "proxy", true),
            ("routing", "proxy", false),
            ("routing", "direct", true),
        ] {
            env.ok(&["routing", "rule-edit", "1", "--use-for", use_for]);
            env.ok(&["routing", "edit", "Mine", "--final", last]);
            // Only DNS is interesting, so nothing may go past the lookup
            env.run(&["connect", "one"]);
            while resolver.accept().is_ok() {}
            // A lookup still open from connecting is shared, so ask more than once
            let was_asked = (0..if asked { 10 } else { 2 }).any(|_| {
                let mut client = TcpStream::connect(("127.0.0.1", http)).unwrap();
                client
                    .write_all(b"GET http://probe.test/ HTTP/1.1\r\nHost: probe.test\r\n\r\n")
                    .unwrap();
                std::thread::sleep(Duration::from_secs(1));
                resolver.accept().is_ok()
            });
            assert_eq!(was_asked, asked, "{core} {use_for} {last}");
        }
    }
}

/// A server that fails once and answers the second time is not removed.
#[test]
#[ignore = "needs the cores"]
fn prune_gives_a_second_chance() {
    let mut env = Env::new();
    let [fast, slow] = start_fast_and_slow(&mut env);
    let silent = Arc::new(AtomicBool::new(true));
    let flaky = start_relay(slow, silent.clone());
    let names = [(fast, "good"), (flaky, "flaky"), (1, "dead")];
    import(&env, names.into_iter().map(|(p, n)| (p, n.to_string())));
    let mut prune = env
        .command(&["server", "prune", "--yes"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let output = std::io::BufReader::new(prune.stdout.take().unwrap());
    for line in std::io::BufRead::lines(output) {
        if line.unwrap().starts_with("Testing 2 that failed") {
            silent.store(false, Ordering::Relaxed);
        }
    }
    assert!(prune.wait().unwrap().success());
    let left = servers(&env);
    let names: Vec<&str> = left.iter().filter_map(|s| s["remarks"].as_str()).collect();
    assert_eq!(names, ["good", "flaky"]);
    assert_ne!(left[1]["test_failed"], true);
}

#[test]
#[ignore = "needs the cores"]
fn a_wireguard_file_connects_with_both_cores() {
    let mut env = Env::new();
    let origin = start_origin();
    let keys = || {
        let pair = env.tool("sing-box", &["generate", "wg-keypair"]);
        (value_of(&pair, "PrivateKey"), value_of(&pair, "PublicKey"))
    };
    let (server_private, server_public) = keys();
    let (private, public) = keys();
    // A UDP port cannot be tried with a connection, so the server also has a SOCKS port
    let (port, ready) = (free_port(), free_port());
    let config = json!({
        "log": {"level": "warn"},
        "inbounds": [{"type": "socks", "listen": "127.0.0.1", "listen_port": ready}],
        "endpoints": [{"type": "wireguard", "tag": "wg", "address": ["10.8.0.1/24"],
            "listen_port": port, "private_key": server_private,
            "peers": [{"public_key": public, "pre_shared_key": server_public,
                "allowed_ips": ["10.8.0.2/32"]}]}],
        "outbounds": [{"type": "direct"}],
        "route": {"rules": [{"inbound": ["wg"], "port": [80], "action": "route-options",
            "override_address": "127.0.0.1", "override_port": origin}]}
    });
    env.start_server("sing-box", config, &[ready]);

    let file = env.file("office.conf");
    let text = format!(
        "[Interface]\nPrivateKey = {private}\nAddress = 10.8.0.2/24\nDNS = 10.8.0.1\n\n[Peer]\n\
         PublicKey = {server_public}\nPresharedKey = {server_public}\nAllowedIPs = 0.0.0.0/0\n\
         Endpoint = 127.0.0.1:{port}\nPersistentKeepalive = 25\n"
    );
    std::fs::write(&file, text).unwrap();
    env.ok(&["import", path_str(&file)]);
    // The tunnel answers for this address with "origin", the real one never does. It must be a
    // public one: every route sends private and documentation networks directly.
    env.ok(&["config", "set", "routing.mode", "global"]);
    env.ok(&["config", "set", "ping.http_ping_url", "custom"]);
    env.ok(&[
        "config",
        "set",
        "ping.http_ping_custom_url",
        "http://9.9.9.9/",
    ]);
    env.ok(&["config", "set", "ping.http_ping_timeout_secs", "5"]);
    for core in ["xray", "singbox"] {
        env.ok(&["server", "set", "office", "core_override", core]);
        env.validate("office", false).unwrap();
        env.validate("office", true).unwrap();
        let tested = env.ok(&["speed", "ping", "office", "--real"]);
        let latency = &servers(&env)[0]["latency"];
        assert!(latency.is_u64(), "{core}: {tested}");
        env.ok(&["server", "set", "office", "latency", ""]);

        let (socks, http) = (free_port().to_string(), free_port());
        env.ok(&["config", "set", "inbound.socks_port", &socks]);
        env.ok(&["config", "set", "inbound.http_port", &http.to_string()]);
        env.ok(&["connect", "office"]);
        let answer = get(http, "9.9.9.9", "");
        assert!(answer.ends_with("origin"), "{core}: {answer}");
        env.ok(&["disconnect"]);
    }

    // The way to a company network that the servers guide describes
    env.ok(&["routing", "create", "Office", "--final", "direct"]);
    env.ok(&["routing", "set", "Office"]);
    env.ok(&[
        "routing",
        "rule-add",
        "--outbound",
        "proxy",
        "--ip",
        "10.20.0.0/16",
    ]);
    env.ok(&["config", "set", "routing.mode", "rule"]);
    env.ok(&[
        "config",
        "set",
        "ping.http_ping_custom_url",
        "http://10.20.0.5/",
    ]);
    for core in ["xray", "singbox"] {
        env.ok(&["server", "set", "office", "core_override", core]);
        env.ok(&["connect", "office"]);
        let port = env.ok(&["config", "show", "--output", "json"]);
        let port: Value = serde_json::from_str(&port).unwrap();
        let port = port["inbound"]["http_port"].as_u64().unwrap() as u16;
        let answer = get(port, "10.20.0.5", "");
        assert!(answer.ends_with("origin"), "{core}: {answer}");
        env.ok(&["disconnect"]);
    }
}

/// With `persist_tunnel` only the core changes. A server that does not even start is no loss.
#[test]
#[ignore = "needs the cores"]
fn switching_in_place_changes_only_the_server() {
    let mut env = Env::new();
    let [fast, slow] = start_fast_and_slow(&mut env);
    let http = free_port();
    for (key, port) in [
        ("inbound.socks_port", free_port()),
        ("inbound.http_port", http),
        ("core.stats_api_port", free_port()),
    ] {
        env.ok(&["config", "set", key, &port.to_string()]);
    }
    let names = [(fast, "one".to_string()), (slow, "two".to_string())];
    import(&env, names.into_iter());
    // Xray refuses this key, but not before it starts
    let options = "security=reality&pbk=bad&sni=h.com";
    env.ok(&[
        "import",
        &format!("vless://{UUID}@127.0.0.1:{fast}?{options}#broken"),
    ]);

    // Windows changes its settings with a tool that is also needed for other things
    let has_proxy = cfg!(unix);
    #[cfg(unix)]
    {
        env.replace_tool("gsettings", "");
        env.replace_tool("networksetup", "All services:\\nWi-Fi\\n");
        env.ok(&["config", "set", "general.system_proxy_enabled", "true"]);
    }
    let run = |args: &[&str]| {
        let mut command = env.command(args);
        command.env("XDG_CURRENT_DESKTOP", "GNOME");
        command.output().unwrap()
    };
    let status = || -> Value {
        serde_json::from_slice(&run(&["status", "--output", "json"]).stdout).unwrap()
    };

    for persist in [false, true] {
        let value = persist.to_string();
        env.ok(&["config", "set", "general.persist_tunnel", &value]);
        assert!(run(&["connect", "one"]).status.success());
        for (server, core) in [("two", "singbox"), ("one", "xray")] {
            env.ok(&["config", "set", "core.default_core", core]);
            let before = env.tool_calls();
            let output = run(&["connect", server]);
            assert!(output.status.success(), "{}", text(&output));
            assert!(get_through_http_proxy(http).ends_with("origin"));
            let status = status();
            assert_eq!(status["server"], server, "{status}");
            assert_eq!(status["http_port"], http, "{status}");
            assert_eq!(status["system_proxy"], has_proxy, "{status}");
            assert_eq!(env.tool_calls() == before, persist || !has_proxy);
        }

        let output = run(&["connect", "broken"]);
        assert!(!output.status.success());
        let error = text(&output);
        assert_eq!(
            error.contains("Still connected to 'one'"),
            persist,
            "{error}"
        );
        let status = status();
        assert_eq!(status["connected"], persist, "{status}");
        assert_eq!(status["system_proxy"], persist && has_proxy, "{status}");
        if persist {
            assert_eq!(status["server"], "one");
            assert_eq!(status["reconnect_needed"], false, "{status}");
            assert!(get_through_http_proxy(http).ends_with("origin"));
            let config: Value =
                serde_json::from_str(&env.ok(&["config", "show", "--output", "json"])).unwrap();
            let one = servers(&env).into_iter().find(|s| s["remarks"] == "one");
            assert_eq!(config["general"]["active_server_id"], one.unwrap()["id"]);
        }
    }
    assert!(run(&["disconnect"]).status.success());
    assert!(TcpStream::connect(("127.0.0.1", http)).is_err());
}

/// Sets a flag when it goes, also after a failed check. Threads would wait for ever.
struct AtTheEnd<'a>(&'a AtomicBool);

impl Drop for AtTheEnd<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// Opens a page like a program that knows nothing of a proxy.
fn open_page(site: Ipv4Addr) -> std::io::Result<String> {
    let started = Instant::now();
    let page = load_page(site);
    if let Err(e) = &page {
        // What is blocked fails at once, and does not keep a program waiting
        if started.elapsed() > Duration::from_secs(1) {
            eprintln!("    no page after {:?}: {e}", started.elapsed());
        }
    }
    page
}

fn load_page(site: Ipv4Addr) -> std::io::Result<String> {
    let limit = Duration::from_secs(3);
    let mut stream = TcpStream::connect_timeout(&SocketAddr::from((site, 80)), limit)
        .map_err(|e| std::io::Error::new(e.kind(), format!("no connection, {e}")))?;
    stream.set_read_timeout(Some(limit))?;
    let request = format!("GET / HTTP/1.1\r\nHost: {site}\r\nConnection: close\r\n\r\n");
    stream.write_all(request.as_bytes())?;
    let mut lines = BufReader::new(stream);
    // Xray takes another second to close the connection
    let mut length = 0;
    loop {
        let mut line = String::new();
        if lines.read_line(&mut line)? == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        let line = line.trim().to_lowercase();
        if let Some(value) = line.strip_prefix("content-length:") {
            length = value.trim().parse().unwrap_or(0);
        }
        if line.is_empty() {
            break;
        }
    }
    let mut page = vec![0; length];
    lines.read_exact(&mut page)?;
    Ok(String::from_utf8_lossy(&page).into_owned())
}

/// TUN with a real device, between two networks that this computer does not notice.
#[cfg(target_os = "linux")]
mod tunnel {
    use super::*;
    use std::os::fd::AsRawFd;

    pub const HOME: Ipv4Addr = Ipv4Addr::new(10, 0, 0, 2);
    /// Public, because every route sends private and documentation networks directly
    pub const SITE: Ipv4Addr = Ipv4Addr::new(9, 9, 9, 9);
    pub const SERVERS: [Ipv4Addr; 2] = [
        Ipv4Addr::new(203, 0, 113, 10),
        Ipv4Addr::new(203, 0, 113, 20),
    ];

    /// A computer at home, and the internet with a site and two servers.
    pub struct Network {
        pub home: String,
        internet: String,
        pub visitors: Arc<Mutex<Vec<IpAddr>>>,
        /// Sends programs at home to the resolver there
        resolv_conf: tempfile::NamedTempFile,
    }

    fn ip(args: &str) {
        let output = Command::new("ip").args(args.split(' ')).output().unwrap();
        assert!(output.status.success(), "ip {args}: {}", text(&output));
    }

    /// Runs `what` and the programs it starts in another network.
    pub fn inside<T: Send>(network: &str, what: impl FnOnce() -> T + Send) -> T {
        let file = std::fs::File::open(format!("/run/netns/{network}")).unwrap();
        std::thread::scope(|threads| {
            let thread = threads.spawn(|| {
                // SAFETY: the descriptor is open, and only this thread moves
                let result = unsafe { libc::setns(file.as_raw_fd(), libc::CLONE_NEWNET) };
                assert_eq!(result, 0, "{}", std::io::Error::last_os_error());
                what()
            });
            thread.join().unwrap()
        })
    }

    impl Network {
        fn new() -> Self {
            static NEXT: AtomicU16 = AtomicU16::new(0);
            let id = format!(
                "{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            );
            let name = |end: &str| format!("v2rayr-{id}-{end}");
            let network = Self {
                home: name("home"),
                internet: name("internet"),
                visitors: Arc::default(),
                resolv_conf: tempfile::NamedTempFile::new().unwrap(),
            };
            let Self { home, internet, .. } = &network;
            for name in [home, internet] {
                ip(&format!("netns add {name}"));
                ip(&format!("-n {name} link set lo up"));
            }
            ip(&format!(
                "-n {home} link add eth0 type veth peer name eth0 netns {internet}"
            ));
            for (name, address) in [(home, HOME), (internet, Ipv4Addr::new(10, 0, 0, 1))] {
                ip(&format!("-n {name} address add {address}/24 dev eth0"));
                ip(&format!("-n {name} link set eth0 up"));
            }
            ip(&format!("-n {home} route add default via 10.0.0.1"));
            for address in [SITE, SERVERS[0], SERVERS[1]] {
                ip(&format!("-n {internet} address add {address}/32 dev lo"));
            }
            // An answer over UDP has to come from the address that was asked
            ip(&format!(
                "-n {internet} route replace 10.0.0.0/24 dev eth0 src {}",
                SERVERS[0]
            ));
            inside(internet, || {
                network.start_site();
                start_dns();
            });
            std::fs::write(&network.resolv_conf, "nameserver 127.0.0.53").unwrap();
            inside(home, start_resolver);
            // New devices need a moment, a longer one on a busy computer
            let started = Instant::now();
            while network.visit().is_none() {
                assert!(started.elapsed().as_secs() < 20, "no network to test with");
            }
            network
        }

        /// Tells every visitor its address. Over UDP it sends everything back.
        fn start_site(&self) {
            let listener = TcpListener::bind((SITE, 80)).unwrap();
            let socket = UdpSocket::bind((SITE, 80)).unwrap();
            let visitors = self.visitors.clone();
            std::thread::spawn(move || {
                let mut packet = [0; 1024];
                while let Ok((size, visitor)) = socket.recv_from(&mut packet) {
                    visitors.lock().unwrap().push(visitor.ip());
                    let _ = socket.send_to(&packet[..size], visitor);
                }
            });
            let visitors = self.visitors.clone();
            std::thread::spawn(move || {
                for mut stream in listener.incoming().flatten() {
                    let visitor = stream.peer_addr().unwrap().ip();
                    visitors.lock().unwrap().push(visitor);
                    std::thread::spawn(move || {
                        let mut request = [0; 1024];
                        let _ = stream.read(&mut request);
                        let body = visitor.to_string();
                        let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}", body.len());
                        let _ = write!(stream, "{head}\r\nConnection: close\r\n\r\n{body}");
                    });
                }
            });
        }

        /// Runs a program at home.
        pub fn run(&self, command: &mut Command) -> Output {
            let file = std::ffi::CString::new(path_str(self.resolv_conf.path())).unwrap();
            inside(&self.home, || {
                let mount = |from: *const libc::c_char, to: &std::ffi::CStr, flags| {
                    let none = std::ptr::null();
                    // SAFETY: the texts live longer than the call
                    unsafe { libc::mount(from, to.as_ptr(), none, flags, none.cast()) }
                };
                let results = [
                    // Only this thread and what it starts see another file then
                    // SAFETY: unshare() touches no memory
                    unsafe { libc::unshare(libc::CLONE_NEWNS) },
                    mount(std::ptr::null(), c"/", libc::MS_REC | libc::MS_PRIVATE),
                    mount(file.as_ptr(), c"/etc/resolv.conf", libc::MS_BIND),
                ];
                assert_eq!(results, [0; 3], "{}", std::io::Error::last_os_error());
                command.output().unwrap()
            })
        }

        /// Nobody gets an answer from a server that is silent.
        pub fn silence(&self, server: usize, is_silent: bool) {
            let change = if is_silent { "add" } else { "del" };
            let (network, address) = (&self.internet, SERVERS[server]);
            ip(&format!(
                "-n {network} rule {change} from {address} blackhole"
            ));
        }

        /// Opens the site all the time meanwhile, which must not see this computer itself.
        pub fn nothing_goes_past<T>(&self, meanwhile: impl FnOnce() -> T) -> T {
            self.visitors.lock().unwrap().clear();
            let (stop, visits) = (AtomicBool::new(false), AtomicU16::new(0));
            let result = std::thread::scope(|threads| {
                let _stop = AtTheEnd(&stop);
                for _ in 0..3 {
                    threads.spawn(|| {
                        while !stop.load(Ordering::Relaxed) {
                            self.visit();
                            visits.fetch_add(1, Ordering::Relaxed);
                            // Each visit keeps a few ports of the computer for a while
                            std::thread::sleep(Duration::from_millis(20));
                        }
                    });
                }
                meanwhile()
            });
            assert!(visits.into_inner() > 20, "hardly any visits");
            let visitors = self.visitors.lock().unwrap().clone();
            assert!(!visitors.contains(&HOME.into()), "past the tunnel");
            result
        }

        /// The address that the site sees.
        pub fn visit(&self) -> Option<IpAddr> {
            let started = Instant::now();
            match inside(&self.home, || open_page(SITE)) {
                Ok(visitor) => visitor.parse().ok(),
                Err(e) => {
                    eprintln!("No answer after {:?}: {e}", started.elapsed());
                    None
                }
            }
        }

        /// The TUN process and its device.
        fn tunnel(&self, env: &Env) -> (String, u32) {
            let index = || unsafe { libc::if_nametoindex(c"tun0".as_ptr()) };
            let pid = std::fs::read_to_string(env.file("tun.pid")).unwrap_or_default();
            (pid, inside(&self.home, index))
        }
    }

    /// Knows only where the first server is.
    fn start_dns() {
        let socket = UdpSocket::bind((SITE, 53)).unwrap();
        std::thread::spawn(move || {
            let mut packet = [0; 512];
            while let Ok((size, visitor)) = socket.recv_from(&mut packet) {
                let question = &packet[12..size];
                // The name, its type and its class. More may follow
                let end = question.iter().position(|b| *b == 0).unwrap() + 5;
                let is_known = question.starts_with(b"\x03one\x04test\0\0\x01");
                let mut answer = [&packet[..2], &[0x81, 0x80, 0, 1, 0, is_known as u8]].concat();
                answer.extend([0; 4]);
                answer.extend(&question[..end]);
                if is_known {
                    answer.extend([0xc0, 12, 0, 1, 0, 1, 0, 0, 0, 1, 0, 4]);
                    answer.extend(SERVERS[0].octets());
                }
                let _ = socket.send_to(&answer, visitor);
            }
        });
    }

    /// Most systems have a program that looks up the names for all others. TUN does not take it
    /// for the core.
    fn start_resolver() {
        let socket = UdpSocket::bind("127.0.0.53:53").unwrap();
        std::thread::spawn(move || {
            let mut packet = [0; 512];
            while let Ok((size, program)) = socket.recv_from(&mut packet) {
                let mut ask = || -> std::io::Result<usize> {
                    let dns = UdpSocket::bind("0.0.0.0:0")?;
                    dns.set_read_timeout(Some(Duration::from_secs(1)))?;
                    dns.send_to(&packet[..size], (SITE, 53))?;
                    dns.recv(&mut packet)
                };
                if let Ok(size) = ask() {
                    let _ = socket.send_to(&packet[..size], program);
                }
            }
        });
    }

    impl Drop for Network {
        fn drop(&mut self) {
            for name in [&self.home, &self.internet] {
                let _ = Command::new("ip").args(["netns", "del", name]).output();
            }
        }
    }

    /// Gives this computer two servers. Returns `None` where TUN cannot be tested.
    pub fn set_up(test: &str) -> Option<(Env, Network)> {
        // SAFETY: geteuid() cannot fail and touches no memory
        if unsafe { libc::geteuid() } != 0 {
            let cores = std::env::var("V2RAYR_TEST_CORES").unwrap();
            let program = std::env::current_exe().unwrap();
            let sudo = |args: &[&str]| Command::new("sudo").arg("-n").args(args).output();
            if !sudo(&["true"]).is_ok_and(|o| o.status.success()) {
                eprintln!("Skipped, because it needs root");
                return None;
            }
            let cores = format!("V2RAYR_TEST_CORES={cores}");
            let args = ["--ignored", "--exact", test];
            let output = sudo(&[&["env", &cores, path_str(&program)], &args[..]].concat());
            let output = output.unwrap();
            assert!(output.status.success(), "{}", text(&output));
            return None;
        }
        let network = Network::new();
        let mut env = Env::new();
        let [first, second] = [free_port(), free_port()];
        let server = json!({
            "log": { "level": "warn" },
            "inbounds": [
                { "type": "shadowsocks", "tag": "in0", "listen": "0.0.0.0", "listen_port": first,
                  "method": "aes-128-gcm", "password": UUID },
                { "type": "vless", "tag": "in1", "listen": "0.0.0.0", "listen_port": second,
                  "users": [{ "uuid": UUID }] }
            ],
            "outbounds": [
                { "type": "direct", "tag": "out0", "inet4_bind_address": SERVERS[0] },
                { "type": "direct", "tag": "out1", "inet4_bind_address": SERVERS[1] }
            ],
            "route": { "rules": [
                { "inbound": ["in0"], "outbound": "out0" },
                { "inbound": ["in1"], "outbound": "out1" }
            ]}
        });
        inside(&network.internet, || {
            env.start_server("sing-box", server, &[first, second])
        });
        let login = base64(format!("aes-128-gcm:{UUID}").as_bytes());
        // The first one runs with Xray, the second one with sing-box
        env.ok(&[
            "import",
            &format!("ss://{login}@{}:{first}#one", SERVERS[0]),
            &format!("vless://{UUID}@{}:{second}?type=tcp#two", SERVERS[1]),
        ]);
        env.ok(&["server", "set", "two", "core_override", "singbox"]);
        env.ok(&["config", "set", "general.tun_mode", "true"]);
        env.ok(&["config", "set", "routing.mode", "global"]);
        env.ok(&["config", "set", "ping.http_ping_url", "custom"]);
        let url = format!("http://{SITE}/");
        env.ok(&["config", "set", "ping.http_ping_custom_url", &url]);
        Some((env, network))
    }

    #[test]
    #[ignore = "needs the cores, and root"]
    fn stays_while_the_server_changes() {
        let Some((env, network)) = set_up("tunnel::stays_while_the_server_changes") else {
            return;
        };
        let connect = |server: &str| inside(&network.home, || env.ok(&["connect", server]));
        assert_eq!(network.visit(), Some(HOME.into()));
        connect("one");
        assert_eq!(network.visit(), Some(SERVERS[0].into()));
        let before = network.tunnel(&env);
        connect("two");
        assert_eq!(network.visit(), Some(SERVERS[1].into()));
        assert_ne!(network.tunnel(&env), before, "a new tunnel by default");

        env.ok(&["config", "set", "general.persist_tunnel", "true"]);
        let before = network.tunnel(&env);
        network.nothing_goes_past(|| {
            for (server, address) in [("one", 0), ("two", 1), ("one", 0)] {
                assert!(connect(server).contains("stayed on"));
                assert_eq!(network.visit(), Some(SERVERS[address].into()), "{server}");
                assert_eq!(network.tunnel(&env), before, "{server}");
            }
        });

        // Connecting to the same server again is for when something hangs
        assert!(!connect("one").contains("stayed on"));
        assert_ne!(network.tunnel(&env), before);
        inside(&network.home, || env.ok(&["disconnect"]));
        assert_eq!(network.tunnel(&env), (String::new(), 0));
        assert_eq!(network.visit(), Some(HOME.into()));
    }
}

/// The kill switch with a real TUN. Whatever stops, nothing goes past it.
mod kill_switch {
    #[cfg(target_os = "linux")]
    use super::tunnel::{inside, set_up, Network, HOME, SERVERS, SITE};
    use super::*;

    /// How a program gets to a site when it knows nothing of a proxy.
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Way {
        Tunnel,
        Past,
        Nowhere,
    }

    /// On Windows the block ends with its guard, until the monitor has started a new one
    const GUARD_KILLED: &str = "guard killed";

    /// A computer with TUN and the servers "one", "two" and "broken".
    struct Computer<'a> {
        env: &'a Env,
        /// Runs a program on it
        run: &'a (dyn Fn(&mut Command) -> Output + Sync),
        visit: &'a (dyn Fn() -> Way + Sync),
        /// Whether a site answers over UDP
        ask: &'a (dyn Fn() -> bool + Sync),
    }

    impl Computer<'_> {
        fn app(&self, args: &[&str]) -> Output {
            (self.run)(&mut self.env.command(args))
        }

        fn ok(&self, args: &[&str]) -> String {
            let output = self.app(args);
            assert!(output.status.success(), "{args:?}: {}", text(&output));
            text(&output)
        }

        fn status(&self) -> Value {
            let output = self.app(&["status", "--output", "json"]);
            serde_json::from_slice(&output.stdout).unwrap()
        }

        /// Kills the program that was started with `args` and the config of TUN.
        fn kill(&self, args: &str) {
            // Systems have several names for the folder of temporary files
            let folder = self.env.dir.path().file_name().unwrap().to_str().unwrap();
            let mut command = if cfg!(windows) {
                let wanted = format!("*{args}*{folder}\\tun_config.json*");
                let mut powershell = Command::new("powershell");
                powershell.args(["-NoProfile", "-Command"]).arg(format!(
                    "$all = Get-CimInstance Win32_Process | Where-Object {{ \
                     $_.ProcessId -ne $PID -and $_.CommandLine -like '{wanted}' }}; \
                     if (!$all) {{ exit 1 }}; \
                     $all | ForEach-Object {{ Stop-Process -Force -Id $_.ProcessId }}"
                ));
                powershell
            } else {
                // The brackets keep it from finding itself
                let (first, rest) = args.split_at(1);
                let wanted = format!("[{first}]{rest}.*{folder}/tun_config.json");
                let mut pkill = as_admin("pkill");
                pkill.args(["-KILL", "-f", &wanted]);
                pkill
            };
            let output = command.output().unwrap();
            assert!(output.status.success(), "{args}: {}", text(&output));
        }

        fn kill_tun(&self) {
            self.kill("run -c ");
        }

        fn wait_for(&self, way: Way) {
            let started = Instant::now();
            while (self.visit)() != way {
                let limit = Duration::from_secs(30);
                assert!(started.elapsed() < limit, "not {way:?}: {}", self.status());
                std::thread::sleep(Duration::from_millis(50));
            }
            eprintln!("    {way:?} after {:?}", started.elapsed());
            if way == Way::Tunnel {
                self.stays_open();
            }
        }

        /// One page is not enough, because Windows still works on the new network card.
        fn stays_open(&self) {
            let started = Instant::now();
            while started.elapsed() < Duration::from_secs(2) {
                assert_eq!((self.visit)(), Way::Tunnel, "{:?}", started.elapsed());
                std::thread::sleep(Duration::from_millis(50));
            }
        }

        fn stays_blocked(&self) {
            let started = Instant::now();
            while started.elapsed() < Duration::from_secs(1) {
                assert_eq!((self.visit)(), Way::Nowhere);
                assert!(!(self.ask)(), "UDP gets out");
            }
            let status = self.status();
            assert_ne!(status["state"], "connected", "{status}");
        }

        fn connect(&self) {
            assert_eq!((self.visit)(), Way::Past, "this computer is offline");
            self.ok(&["config", "set", "general.kill_switch", "true"]);
            // One that never worked leaves nothing behind
            assert!(!self.app(&["connect", "broken"]).status.success());
            self.wait_for(Way::Past);

            self.ok(&["connect", "one"]);
            self.stays_open();
            let status = self.status();
            assert_eq!(status["kill_switch"], true, "{status}");
            assert_eq!(status["state"], "connected", "{status}");
            let started = Instant::now();
            while !(self.ask)() {
                assert!(started.elapsed().as_secs() < 10, "no UDP in the tunnel");
            }
        }

        /// Stops one thing after the other, while programs use the internet all the time.
        fn stays_protected(&self) {
            let config = self.env.file("tun_config.json");
            let (stop, visits) = (AtomicBool::new(false), AtomicU16::new(0));
            // What was going on, now and whenever something got past the tunnel
            let (event, leaks) = (Mutex::new(""), Mutex::new(Vec::new()));
            let now = |what| {
                eprintln!("{what}");
                *event.lock().unwrap() = what;
            };
            let visit = || {
                // Each visit keeps a few ports of the computer for a while
                let pause = if cfg!(target_os = "linux") { 20 } else { 100 };
                while !stop.load(Ordering::Relaxed) {
                    let before = *event.lock().unwrap();
                    let way = (self.visit)();
                    let events = [before, *event.lock().unwrap()];
                    let is_open = cfg!(windows) && events.contains(&GUARD_KILLED);
                    if way == Way::Past && !is_open {
                        leaks.lock().unwrap().push(before);
                    }
                    visits.fetch_add(1, Ordering::Relaxed);
                    std::thread::sleep(Duration::from_millis(pause));
                }
            };
            std::thread::scope(|threads| {
                let _stop = AtTheEnd(&stop);
                for _ in 0..3 {
                    threads.spawn(visit);
                }
                now("TUN killed");
                self.kill_tun();
                self.wait_for(Way::Tunnel);

                now("TUN cannot start");
                let good = std::fs::read(&config).unwrap();
                std::fs::write(&config, "broken").unwrap();
                self.kill_tun();
                self.stays_blocked();
                std::fs::write(&config, good).unwrap();
                self.wait_for(Way::Tunnel);

                now("core killed");
                kill(self.status()["pid"].as_u64().unwrap());
                self.wait_for(Way::Tunnel);

                now("another server");
                self.ok(&["connect", "two"]);
                self.stays_open();

                now("a server that cannot work");
                assert!(!self.app(&["connect", "broken"]).status.success());
                self.stays_blocked();
                self.ok(&["connect", "one"]);
                self.stays_open();

                now(GUARD_KILLED);
                let good = std::fs::read(&config).unwrap();
                std::fs::write(&config, "broken").unwrap();
                self.kill_tun();
                // Until the monitor knows that TUN is down
                std::thread::sleep(Duration::from_secs(4));
                self.kill("guard --singbox ");
                if cfg!(unix) {
                    self.stays_blocked();
                }
                std::fs::write(&config, good).unwrap();
                self.wait_for(Way::Tunnel);

                now("another server in place");
                self.ok(&["config", "set", "general.persist_tunnel", "true"]);
                self.ok(&["connect", "two"]);
                self.stays_open();
                assert!(self.ok(&["connect", "one"]).contains("stayed on"));
                self.stays_open();
            });
            let (visits, leaks) = (visits.into_inner(), leaks.into_inner().unwrap());
            assert!(visits > 100, "only {visits} visits");
            assert!(leaks.is_empty(), "past the tunnel: {leaks:?}");
        }

        fn disconnect(&self) {
            self.ok(&["disconnect"]);
            self.wait_for(Way::Past);
            let status = self.status();
            assert_eq!(status["kill_switch"], false, "{status}");
            for name in ["tun.pid", "kill_switch.active"] {
                assert!(!self.env.file(name).exists(), "{name}");
            }
        }
    }

    /// Shows what was going on when a check failed. Nobody can look at a computer of the CI.
    struct Report<'a>(&'a Computer<'a>);

    impl Report<'_> {
        fn print(&self) {
            let Self(computer) = self;
            for name in ["app.log", "tun-start.log"] {
                let log = computer.env.file("logs").join(name);
                let log = std::fs::read_to_string(log).unwrap_or_default();
                eprintln!("--- {name}\n{log}");
            }
            let commands: &[&[&str]] = match std::env::consts::OS {
                "linux" => &[
                    &["nft", "list", "ruleset"],
                    &["ip", "rule"],
                    &["ip", "addr"],
                ],
                "macos" => &[
                    &["pfctl", "-s", "info"],
                    &["pfctl", "-s", "rules"],
                    &["pfctl", "-a", "com.apple/v2rayr", "-v", "-s", "rules"],
                    &["netstat", "-rn", "-f", "inet"],
                    &["pgrep", "-fl", "sing-box|v2rayr|xray"],
                ],
                _ => &[&["route", "print", "-4"], &["tasklist", "/v", "/fo", "csv"]],
            };
            for args in commands {
                let output = (computer.run)(as_admin(args[0]).args(&args[1..]));
                eprintln!("--- {}\n{}", args.join(" "), text(&output));
            }
        }
    }

    impl Drop for Report<'_> {
        fn drop(&mut self) {
            if std::thread::panicking() {
                self.print();
            }
        }
    }

    fn as_admin(program: &str) -> Command {
        // SAFETY: geteuid() cannot fail and touches no memory
        #[cfg(unix)]
        if unsafe { libc::geteuid() } != 0 {
            let mut command = Command::new("sudo");
            command.args(["-n", program]);
            return command;
        }
        Command::new(program)
    }

    fn answers_over_udp(site: Ipv4Addr, port: u16, question: &[u8]) -> bool {
        let ask = || -> std::io::Result<usize> {
            let socket = UdpSocket::bind("0.0.0.0:0")?;
            socket.set_read_timeout(Some(Duration::from_secs(1)))?;
            socket.connect((site, port))?;
            socket.send(question)?;
            socket.recv(&mut [0; 512])
        };
        ask().is_ok()
    }

    /// Has a computer between two networks of its own, which others do not notice.
    #[cfg(target_os = "linux")]
    fn at_home(test: &str, what: impl FnOnce(&Computer, &Network)) {
        let Some((env, network)) = set_up(&format!("kill_switch::{test}")) else {
            return;
        };
        add_broken_server(&env);
        let home = &network.home;
        let computer = Computer {
            env: &env,
            run: &|command| network.run(command),
            visit: &|| match inside(home, || open_page(SITE)) {
                Ok(visitor) if visitor == HOME.to_string() => Way::Past,
                Ok(_) => Way::Tunnel,
                Err(_) => Way::Nowhere,
            },
            ask: &|| inside(home, || answers_over_udp(SITE, 80, b"hello")),
        };
        let _report = Report(&computer);
        what(&computer, &network);
        computer.disconnect();
        let rules = (computer.run)(Command::new("nft").args(["list", "ruleset"]));
        assert_eq!(text(&rules), "");
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "needs the cores, and root"]
    fn nothing_goes_past_a_broken_tunnel() {
        at_home("nothing_goes_past_a_broken_tunnel", |computer, network| {
            computer.connect();
            network.visitors.lock().unwrap().clear();
            computer.stays_protected();
            // Something can get out without an answer
            let visitors = network.visitors.lock().unwrap().clone();
            assert!(!visitors.contains(&HOME.into()), "past the tunnel");
        });
    }

    /// Waits until the site is visited through this server, and returns the state then.
    #[cfg(target_os = "linux")]
    fn wait_for_server(computer: &Computer, network: &Network, server: usize) -> Value {
        let started = Instant::now();
        while network.visit() != Some(SERVERS[server].into()) {
            let needed = started.elapsed();
            let status = computer.status();
            assert!(needed < Duration::from_secs(100), "{server}: {status}");
            std::thread::sleep(Duration::from_millis(200));
        }
        eprintln!("server {server} after {:?}", started.elapsed());
        let status = computer.status();
        assert_eq!(status["state"], "connected", "{status}");
        status
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "needs the cores, and root"]
    fn the_next_server_takes_over_inside_the_tunnel() {
        let test = "the_next_server_takes_over_inside_the_tunnel";
        at_home(test, |computer, network| {
            computer.ok(&["config", "set", "dns.direct_dns", &SITE.to_string()]);
            computer.connect();
            computer.ok(&["connect", "two"]);
            // TUN runs already, and does not know this name yet
            computer.ok(&["server", "set", "one", "address", "one.test"]);
            computer.ok(&["fallback", "set", "one"]);
            network.nothing_goes_past(|| {
                network.silence(1, true);
                let status = wait_for_server(computer, network, 0);
                assert_eq!(status["instead_of"], "two", "{status}");
                assert_eq!(status["reconnect_needed"], false, "{status}");
            });
        });
    }

    /// Without the kill switch, v2rayr would give up here.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "needs the cores, and root"]
    fn servers_are_tried_until_the_core_runs_with_one() {
        let test = "servers_are_tried_until_the_core_runs_with_one";
        at_home(test, |computer, network| {
            computer.connect();
            computer.ok(&["fallback", "set", "two"]);
            let break_core = |config: &str| {
                std::fs::write(computer.env.file(config), "broken").unwrap();
                kill(computer.status()["pid"].as_u64().unwrap());
            };
            network.nothing_goes_past(|| {
                break_core("generated_config.json");
                let status = wait_for_server(computer, network, 1);
                assert_eq!(status["instead_of"], "one", "{status}");

                network.silence(0, true);
                break_core("singbox_config.json");
                let started = Instant::now();
                // The core is started three times at first, then the 1st server is tested
                while started.elapsed() < Duration::from_secs(25) {
                    computer.stays_blocked();
                }
                let status = computer.status();
                assert_eq!(status["state"], "restarting", "{status}");
                assert_eq!(status["server"], "two", "{status}");
                network.silence(0, false);
                let status = wait_for_server(computer, network, 0);
                assert!(status["instead_of"].is_null(), "{status}");
            });
        });
    }

    /// The same with the routes and the firewall of the system itself.
    #[test]
    #[ignore = "needs the cores, and takes this computer off the internet"]
    fn nothing_goes_past_a_broken_tunnel_of_this_computer() {
        /// Answers everybody, as a site and over UDP
        const SITE: Ipv4Addr = Ipv4Addr::new(1, 1, 1, 1);
        /// For the address of example.com
        const QUESTION: &[u8] = b"\x12\x34\x01\0\0\x01\0\0\0\0\0\0\x07example\x03com\0\0\x01\0\x01";
        const LIMIT: Duration = Duration::from_secs(480);
        if std::env::var_os("V2RAYR_TEST_KILL_SWITCH").is_none() {
            eprintln!("Skipped, because V2RAYR_TEST_KILL_SWITCH is not set");
            return;
        }
        let mut env = Env::new();
        let (port, origin) = (free_port(), start_origin());
        // Everything else goes to the real internet, which this computer still needs
        let server = json!({
            "log": { "loglevel": "warning" },
            "inbounds": [{ "listen": "127.0.0.1", "port": port, "protocol": "vless",
                "settings": { "clients": [{ "id": UUID }], "decryption": "none" } }],
            "outbounds": [
                { "tag": "internet", "protocol": "freedom" },
                { "tag": "origin", "protocol": "freedom", "settings": {
                    "redirect": format!("127.0.0.1:{origin}"),
                    "firewall": [{ "action": "allow" }] } }
            ],
            "routing": { "rules": [{ "ip": [SITE], "port": 80, "outboundTag": "origin" }] }
        });
        env.start_server("xray", server, &[port]);
        import(
            &env,
            ["one", "two"].map(|name| (port, name.into())).into_iter(),
        );
        env.ok(&["server", "set", "two", "core_override", "singbox"]);
        add_broken_server(&env);
        let url = format!("http://{SITE}/");
        for (key, value) in [
            ("general.tun_mode", "true"),
            ("general.system_proxy_enabled", "false"),
            ("routing.mode", "global"),
            ("dns.remote_dns", &SITE.to_string()),
            ("ping.http_ping_url", "custom"),
            ("ping.http_ping_custom_url", &url),
        ] {
            env.ok(&["config", "set", key, value]);
        }
        let computer = Computer {
            env: &env,
            run: &|command| command.output().unwrap(),
            visit: &|| match open_page(SITE) {
                Ok(page) if page == "origin" => Way::Tunnel,
                Ok(_) => Way::Past,
                Err(_) => Way::Nowhere,
            },
            ask: &|| answers_over_udp(SITE, 53, QUESTION),
        };
        let is_done = AtomicBool::new(false);
        std::thread::scope(|threads| {
            let _done = AtTheEnd(&is_done);
            threads.spawn(|| {
                let started = Instant::now();
                while !is_done.load(Ordering::Relaxed) {
                    if started.elapsed() > LIMIT {
                        Report(&computer).print();
                        computer.app(&["disconnect"]);
                        std::process::exit(1);
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
            });
            let _report = Report(&computer);
            #[cfg(windows)]
            if explore::run(&computer, SITE) {
                return;
            }
            computer.connect();
            computer.stays_protected();
            computer.disconnect();
        });
    }

    /// Only until it is known why a page hangs now and then on Windows. Connects again and again
    /// while programs open pages, and shows what Windows did around each hang.
    #[cfg(windows)]
    mod explore {
        use super::*;
        use chrono::{DateTime, TimeDelta, Utc};
        use windows_sys::Win32::NetworkManagement::IpHelper::*;
        use windows_sys::Win32::Networking::WinSock::{AF_INET, AF_INET6, AF_UNSPEC};

        const HERE: Ipv4Addr = Ipv4Addr::new(172, 18, 0, 1);
        const HERE6: [u8; 16] = [
            0xfd, 0xfe, 0xdc, 0xba, 0x98, 0x76, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1,
        ];
        const TIME: Duration = Duration::from_secs(230);
        type Time = DateTime<Utc>;

        /// `V2RAYR_ROUNDS` says what happens again and again: the whole "test", or reconnects
        /// that are "guarded" by the kill switch or "plain".
        pub fn run(computer: &Computer, site: Ipv4Addr) -> bool {
            let Ok(mode) = std::env::var("V2RAYR_EXPLORE") else {
                return false;
            };
            let rounds = std::env::var("V2RAYR_ROUNDS").unwrap();
            eprintln!("{mode}, {rounds}");
            match rounds.as_str() {
                "test" => whole_test(computer),
                _ => reconnects(computer, site, rounds == "guarded"),
            }
            true
        }

        fn clock(at: Time) -> String {
            at.format("%H:%M:%S%.3f").to_string()
        }

        struct Visit {
            at: Time,
            /// Milliseconds until there was a connection, and until the page was there
            connected: Option<i64>,
            done: Option<i64>,
            result: String,
        }

        impl Visit {
            fn is_good(&self) -> bool {
                self.result == "tunnel" && self.done.is_some_and(|ms| ms < 900)
            }

            fn show(&self) -> String {
                let (connected, done) = (self.connected.unwrap_or(-1), self.done.unwrap_or(-1));
                format!("{} {connected}/{done} {}", clock(self.at), self.result)
            }
        }

        #[derive(Default)]
        struct Record {
            visits: Mutex<Vec<Visit>>,
            cards: Mutex<Vec<(Time, String)>>,
            /// Pages are only opened around a reconnect, because each keeps a few ports
            is_busy: AtomicBool,
            stop: AtomicBool,
        }

        impl Record {
            fn open_pages(&self, site: Ipv4Addr) {
                while !self.stop.load(Ordering::Relaxed) {
                    if self.is_busy.load(Ordering::Relaxed) {
                        self.open_page(site);
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
            }

            fn open_page(&self, site: Ipv4Addr) {
                let at = Utc::now();
                let index = {
                    let mut visits = self.visits.lock().unwrap();
                    visits.push(Visit {
                        at,
                        connected: None,
                        done: None,
                        result: String::new(),
                    });
                    visits.len() - 1
                };
                let (connected, result) = page(site);
                let done = (Utc::now() - at).num_milliseconds();
                let mut visits = self.visits.lock().unwrap();
                let visit = &mut visits[index];
                (visit.connected, visit.done) = (connected, Some(done));
                visit.result = result;
            }

            /// Notes each change of the cards that have an address of the tunnel, whether programs
            /// can use the address, and whether the system sends the internet there.
            fn watch_cards(&self) {
                let mut last = String::new();
                while !self.stop.load(Ordering::Relaxed) {
                    let bind = UdpSocket::bind((HERE, 0)).is_ok();
                    let route = || {
                        let socket = UdpSocket::bind("0.0.0.0:0")?;
                        socket.connect("192.0.2.1:9")?;
                        socket.local_addr()
                    };
                    let is_open = route().is_ok_and(|from| from.ip() == HERE);
                    let now = format!("{} | bind {bind} | open {is_open}", cards());
                    if now != last {
                        let mut cards = self.cards.lock().unwrap();
                        cards.push((Utc::now(), now.clone()));
                        last = now;
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
            }

            fn show(&self, from: Time, to: Time) {
                eprintln!("--- cards, {} to {}", clock(from), clock(to));
                let cards = self.cards.lock().unwrap();
                let before = cards.iter().rev().find(|(at, _)| *at < from);
                let during = cards.iter().filter(|(at, _)| (from..to).contains(at));
                for (at, state) in before.into_iter().chain(during) {
                    eprintln!("{} {state}", clock(*at));
                }
            }
        }

        fn cards() -> String {
            let mut cards = Vec::new();
            let mut table = std::ptr::null_mut();
            // SAFETY: on success there is a table with `NumEntries` rows, which is freed once
            unsafe {
                if GetUnicastIpAddressTable(AF_UNSPEC, &mut table) != 0 {
                    return "no table".to_string();
                }
                let rows = std::ptr::addr_of!((*table).Table).cast::<MIB_UNICASTIPADDRESS_ROW>();
                let rows = std::slice::from_raw_parts(rows, (*table).NumEntries as usize);
                for row in rows {
                    let address = &row.Address;
                    let name = match address.si_family {
                        AF_INET
                            if address.Ipv4.sin_addr.S_un.S_addr.to_ne_bytes() == HERE.octets() =>
                        {
                            "v4"
                        }
                        AF_INET6 if address.Ipv6.sin6_addr.u.Byte == HERE6 => "v6",
                        _ => continue,
                    };
                    let mut card = MIB_IF_ROW2 {
                        InterfaceLuid: row.InterfaceLuid,
                        ..Default::default()
                    };
                    let state = match GetIfEntry2(&mut card) {
                        0 => format!("up {}, media {}", card.OperStatus, card.MediaConnectState),
                        error => format!("error {error}"),
                    };
                    cards.push(format!(
                        "{name} on {} {:x} ({state}, dad {})",
                        row.InterfaceIndex, row.InterfaceLuid.Value, row.DadState
                    ));
                }
                FreeMibTable(table.cast());
            }
            cards.join(", ")
        }

        /// Milliseconds until there was a connection, and which way the page came.
        fn page(site: Ipv4Addr) -> (Option<i64>, String) {
            let (started, limit) = (Instant::now(), Duration::from_secs(4));
            let mut stream = match TcpStream::connect_timeout(&(site, 80).into(), limit) {
                Ok(stream) => stream,
                Err(e) => return (None, format!("NO CONNECTION {:?}", e.kind())),
            };
            let connected = Some(started.elapsed().as_millis() as i64);
            let own = stream.local_addr().map_or(0, |address| address.port());
            let _ = stream.set_read_timeout(Some(limit));
            let request = format!("GET / HTTP/1.1\r\nHost: {site}\r\nConnection: close\r\n\r\n");
            if let Err(e) = stream.write_all(request.as_bytes()) {
                return (connected, format!("NOT SENT {:?} from {own}", e.kind()));
            }
            let (mut answer, mut buffer) = (Vec::new(), [0; 4096]);
            loop {
                match stream.read(&mut buffer) {
                    Ok(0) => return (connected, format!("CLOSED from {own}")),
                    Ok(length) => answer.extend_from_slice(&buffer[..length]),
                    Err(e) => return (connected, format!("NO ANSWER {:?} from {own}", e.kind())),
                }
                if answer.ends_with(b"origin") {
                    return (connected, "tunnel".to_string());
                }
                if String::from_utf8_lossy(&answer).contains("cloudflare") {
                    return (connected, format!("PAST from {own}"));
                }
            }
        }

        fn whole_test(computer: &Computer) {
            let record = Record::default();
            let (record, started) = (&record, Instant::now());
            std::thread::scope(|threads| {
                let _stop = AtTheEnd(&record.stop);
                threads.spawn(|| record.watch_cards());
                let _after_a_failure = AfterAFailure(record, computer.env);
                let mut round = 0;
                while started.elapsed() < TIME {
                    round += 1;
                    eprintln!("=== round {round}");
                    computer.ok(&["config", "set", "general.persist_tunnel", "false"]);
                    computer.connect();
                    computer.stays_protected();
                    computer.disconnect();
                }
                eprintln!("=== {round} rounds");
            });
        }

        struct AfterAFailure<'a>(&'a Record, &'a Env);

        impl Drop for AfterAFailure<'_> {
            fn drop(&mut self) {
                if std::thread::panicking() {
                    let (from, to) = (Utc::now() - TimeDelta::seconds(12), Utc::now());
                    connections();
                    self.0.show(from, to);
                    what_was_dropped(self.1, from, to);
                }
            }
        }

        fn reconnects(computer: &Computer, site: Ipv4Addr, guarded: bool) {
            let guard = guarded.to_string();
            computer.ok(&["config", "set", "general.kill_switch", &guard]);
            let trace = std::env::var("V2RAYR_TRACE").is_ok_and(|v| v == "true");
            let trace = trace.then(|| Trace::start(computer.env));
            let record = Record::default();
            let (record, started) = (&record, Instant::now());
            let mut windows = Vec::new();
            let (mut round, mut failed, mut hung, mut past) = (0, 0, 0, 0);
            std::thread::scope(|threads| {
                let _stop = AtTheEnd(&record.stop);
                threads.spawn(|| record.watch_cards());
                for _ in 0..4 {
                    threads.spawn(|| record.open_pages(site));
                }
                while started.elapsed() < TIME {
                    round += 1;
                    record.is_busy.store(true, Ordering::Relaxed);
                    let before = match round % 4 {
                        2 => trouble("core killed, ", record, || {
                            let pid = computer.status()["pid"].as_u64();
                            pid.into_iter().for_each(kill);
                        }),
                        0 if guarded => trouble("TUN killed, ", record, || {
                            let kill = std::panic::AssertUnwindSafe(|| computer.kill_tun());
                            let _ = std::panic::catch_unwind(kill);
                        }),
                        _ => String::new(),
                    };
                    let server = ["one", "two"][round % 2];
                    let from = Utc::now();
                    let output = computer.app(&["connect", server]);
                    let connected = Utc::now();
                    let is_connected = output.status.success();
                    let until = connected + TimeDelta::milliseconds(1500);
                    let mut is_looked_at = false;
                    // The others may still wait for what they began before
                    loop {
                        let now = Utc::now();
                        if now < until {
                            threads.spawn(|| record.open_page(site));
                        } else {
                            record.is_busy.store(false, Ordering::Relaxed);
                        }
                        std::thread::sleep(Duration::from_millis(70));
                        let now = Utc::now();
                        let hangs = |visit: &Visit| {
                            let time = TimeDelta::milliseconds(700);
                            visit.done.is_none() && visit.at > connected && now - visit.at > time
                        };
                        let visits = record.visits.lock().unwrap();
                        let (is_hanging, is_done) = (
                            visits.iter().any(hangs),
                            visits.iter().all(|visit| visit.done.is_some()),
                        );
                        drop(visits);
                        if is_hanging && !is_looked_at && hung < 3 {
                            is_looked_at = true;
                            connections();
                        }
                        if now > until && is_done {
                            break;
                        }
                    }
                    let to = Utc::now();
                    let visits = std::mem::take(&mut *record.visits.lock().unwrap());
                    let after: Vec<_> = visits.iter().filter(|v| v.at > connected).collect();
                    let hangs = after.iter().any(|visit| !visit.is_good()) && is_connected;
                    let leaks = visits.iter().filter(|v| v.result.starts_with("PAST"));
                    let leaks = if guarded && round > 1 {
                        leaks.count()
                    } else {
                        0
                    };
                    let slowest = after.iter().filter_map(|visit| visit.done).max();
                    eprintln!(
                        "{} round {round}: {before}{server} in {} ms, then {} pages in {} ms{}{}{}",
                        clock(from),
                        (connected - from).num_milliseconds(),
                        after.len(),
                        slowest.unwrap_or(-1),
                        if hangs { ", HANGS" } else { "" },
                        if leaks > 0 { ", PAST THE TUNNEL" } else { "" },
                        if is_connected { "" } else { ", FAILED" },
                    );
                    past += leaks;
                    let is_new = (hangs && hung < 3) || (!is_connected && failed < 3) || leaks > 0;
                    if is_new || round <= 2 {
                        record.show(from, to);
                    }
                    if is_new {
                        eprintln!("--- {}", text(&output));
                        for visit in visits.iter().filter(|v| !v.is_good()) {
                            eprintln!("{}", visit.show());
                        }
                        let log = computer.env.file("logs").join("tun-start.log");
                        let log = std::fs::read(log).unwrap_or_default();
                        let log = String::from_utf8_lossy(&log);
                        let lines: Vec<&str> = log.lines().collect();
                        eprintln!("--- tun-start.log, {} lines", lines.len());
                        lines.iter().take(150).for_each(|line| eprintln!("{line}"));
                        what_was_dropped(computer.env, from, to);
                        windows.push((from, to));
                    }
                    failed += usize::from(!is_connected);
                    hung += usize::from(hangs);
                }
            });
            eprintln!("=== {round} rounds, {failed} FAILED, {hung} HANG, {past} pages PAST");
            let now = Utc::now();
            what_was_dropped(computer.env, now - TimeDelta::seconds(60), now);
            if let Some(trace) = trace {
                trace.stop(&windows);
            }
            computer.ok(&["disconnect"]);
        }

        /// Stops something, and waits until v2rayr has brought it back.
        fn trouble(name: &str, record: &Record, stop: impl FnOnce()) -> String {
            stop();
            let killed = Utc::now();
            let is_back = |visit: &Visit| visit.at > killed && visit.is_good();
            while !record.visits.lock().unwrap().iter().any(is_back) {
                if (Utc::now() - killed).num_seconds() > 20 {
                    return format!("{name}NOT BACK, ");
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            let needed = (Utc::now() - killed).num_milliseconds();
            format!("{name}back after {needed} ms, ")
        }

        fn run_program(program: &str, args: &[&str]) -> String {
            match Command::new(program).args(args).output() {
                Ok(output) => text(&output),
                Err(e) => format!("{program}: {e}"),
            }
        }

        /// What the system knows about the connections in the tunnel while one hangs.
        fn connections() {
            eprintln!("--- connections at {}", clock(Utc::now()));
            let all = run_program("netstat", &["-ano", "-p", "tcp"]);
            let ours = all.lines().filter(|line| line.contains("172.18.0."));
            let lines: Vec<&str> = ours.filter(|line| !line.contains("TIME_WAIT")).collect();
            lines.iter().take(60).for_each(|line| eprintln!("{line}"));
        }

        /// Every packet that opens a connection in the tunnel, and where Windows lost it.
        struct Trace(PathBuf);

        impl Trace {
            fn start(env: &Env) -> Self {
                let file = env.file("trace.etl");
                let filter = "filter add opens -i 172.18.0.1 -t TCP SYN";
                let filter: Vec<&str> = filter.split(' ').collect();
                eprintln!("{}", run_program("pktmon", &filter));
                let path = file.to_str().unwrap();
                let start = ["start", "--capture", "--pkt-size", "0", "--file-name", path];
                eprintln!("{}", run_program("pktmon", &start));
                Self(file)
            }

            fn stop(&self, windows: &[(Time, Time)]) {
                eprintln!("{}", run_program("pktmon", &["stop"]));
                run_program("pktmon", &["filter", "remove"]);
                let file = self.0.with_extension("txt");
                let (from, to) = (self.0.to_str().unwrap(), file.to_str().unwrap());
                eprintln!("{}", run_program("pktmon", &["etl2txt", from, "--out", to]));
                let trace = read(&file);
                let lines: Vec<&str> = trace.lines().collect();
                for (from, to) in windows.iter().take(2) {
                    let (from, to) = (clock(*from), clock(*to));
                    eprintln!("--- trace from {from} to {to}");
                    let (mut is_inside, mut shown) = (false, 0);
                    for line in &lines {
                        // Lines without a time belong to the one before
                        if let Some(i) = line.find("::20") {
                            let time = line.get(i + 13..i + 25).unwrap_or("");
                            is_inside = time >= from.as_str() && time <= to.as_str();
                        }
                        let is_wanted = is_inside && !line.contains("Counters");
                        if is_wanted && shown < 500 {
                            shown += 1;
                            eprintln!("{}", line.trim_end());
                        }
                    }
                }
            }
        }

        /// Programs of Windows write UTF-8 or UTF-16.
        fn read(file: &Path) -> String {
            let bytes = std::fs::read(file).unwrap_or_default();
            match bytes.strip_prefix(b"\xff\xfe") {
                Some(bytes) => {
                    let pairs = bytes.as_chunks::<2>().0.iter();
                    let units: Vec<u16> = pairs.map(|pair| u16::from_le_bytes(*pair)).collect();
                    String::from_utf16_lossy(&units)
                }
                None => String::from_utf8_lossy(&bytes).into_owned(),
            }
        }

        fn show(env: &Env, what: &str) -> String {
            let file = env.file(&format!("{what}.xml"));
            let target = format!("file={}", file.display());
            let result = run_program("netsh", &["wfp", "show", what, &target]);
            let xml = read(&file);
            eprintln!("--- {what}, {} bytes, {}", xml.len(), result.trim());
            xml
        }

        /// The texts of all elements with this name.
        fn all<'a>(xml: &'a str, name: &str) -> Vec<&'a str> {
            let (start, end) = (format!("<{name}>"), format!("</{name}>"));
            let parts = xml.split(&start).skip(1);
            parts.filter_map(|part| part.split(&end).next()).collect()
        }

        fn one<'a>(xml: &'a str, name: &str) -> &'a str {
            all(xml, name).first().copied().unwrap_or("")
        }

        fn what_was_dropped(env: &Env, from: Time, to: Time) {
            let events = show(env, "netevents");
            let events: Vec<&str> = events.split("<header>").skip(1).collect();
            let time = |at: Time| at.format("%Y-%m-%dT%H:%M:%S%.3f").to_string();
            let (from, to) = (time(from), time(to));
            let ours = events.iter().filter(|event| {
                let at = one(event, "timeStamp");
                let addresses = [one(event, "localAddrV4"), one(event, "remoteAddrV4")];
                at >= from.as_str()
                    && at <= to.as_str()
                    && addresses.iter().any(|a| a.starts_with("172.18.0."))
            });
            let ours: Vec<_> = ours.collect();
            eprintln!("--- {} events, {} in the tunnel", events.len(), ours.len());
            if let Some(event) = ours.last() {
                let text: String = event.chars().take(3000).collect();
                eprintln!("the last one: {text}");
            }
            let mut ids = Vec::new();
            for event in ours.iter().take(200) {
                let filters = all(event, "filterId");
                eprintln!(
                    "{} {} {}:{} {}:{} layer {} {} by {:?} in {:?}",
                    one(event, "timeStamp"),
                    one(event, "type"),
                    one(event, "localAddrV4"),
                    one(event, "localPort"),
                    one(event, "remoteAddrV4"),
                    one(event, "remotePort"),
                    one(event, "layerId"),
                    one(event, "msFwpDirection"),
                    filters,
                    all(event, "subLayer"),
                );
                ids.extend(filters);
            }
            ids.sort();
            ids.dedup();
            if ids.is_empty() {
                return;
            }
            let state = show(env, "state");
            for part in state.split("<filterKey>").skip(1) {
                let id = one(part, "filterId");
                if ids.contains(&id) {
                    let names = [one(part, "name"), one(part, "description")];
                    let (group, layer) = (one(part, "subLayerKey"), one(part, "layerKey"));
                    eprintln!("filter {id} {names:?} {group} {layer}");
                }
            }
        }
    }

    /// Xray refuses its key, but not before it starts.
    fn add_broken_server(env: &Env) {
        let options = "security=reality&pbk=bad&sni=h.com#broken";
        env.ok(&["import", &format!("vless://{UUID}@127.0.0.1:1?{options}")]);
    }

    /// Without TUN it is the system proxy that has to stay, until the core works again.
    #[cfg(unix)]
    #[test]
    #[ignore = "needs the cores"]
    fn the_system_proxy_stays_until_the_core_works_again() {
        let mut env = Env::new();
        let [server, _] = start_fast_and_slow(&mut env);
        import(&env, [(server, "one".to_string())].into_iter());
        let http = free_port();
        for (key, value) in [
            ("inbound.socks_port", free_port().to_string()),
            ("inbound.http_port", http.to_string()),
            ("core.stats_api_port", free_port().to_string()),
            ("general.system_proxy_enabled", "true".to_string()),
            ("general.kill_switch", "true".to_string()),
        ] {
            env.ok(&["config", "set", key, &value]);
        }
        env.replace_tool("gsettings", "");
        env.replace_tool("networksetup", "All services:\\nWi-Fi\\n");
        let run = |args: &[&str]| {
            let mut command = env.command(args);
            command.env("XDG_CURRENT_DESKTOP", "GNOME");
            let output = command.output().unwrap();
            assert!(output.status.success(), "{args:?}: {}", text(&output));
            String::from_utf8(output.stdout).unwrap()
        };
        let status =
            || -> Value { serde_json::from_str(&run(&["status", "--output", "json"])).unwrap() };
        run(&["connect", "one"]);
        let calls = env.tool_calls();
        assert!(!calls.is_empty());

        let config = env.file("generated_config.json");
        let good = std::fs::read(&config).unwrap();
        std::fs::write(&config, "broken").unwrap();
        kill(status()["pid"].as_u64().unwrap());
        // The monitor looks every 3 seconds, and gives up after 12 more without the kill switch
        std::thread::sleep(Duration::from_secs(20));
        let status_now = status();
        assert_ne!(status_now["state"], "connected", "{status_now}");
        assert_eq!(status_now["system_proxy"], true, "{status_now}");

        std::fs::write(&config, good).unwrap();
        let started = Instant::now();
        while TcpStream::connect(("127.0.0.1", http)).is_err() {
            assert!(started.elapsed().as_secs() < 20, "{}", status());
            std::thread::sleep(Duration::from_millis(200));
        }
        assert!(get_through_http_proxy(http).ends_with("origin"));
        assert_eq!(env.tool_calls(), calls, "the system proxy was changed");
        run(&["disconnect"]);
        assert_ne!(env.tool_calls(), calls);
    }
}
