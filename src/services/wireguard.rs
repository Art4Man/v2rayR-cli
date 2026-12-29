//! WireGuard's own configuration files, as `wg-quick` and most VPN providers use them.

use crate::models::profile::{ConfigType, ProfileItem};
use crate::services::share_link::parse_host_port;
use anyhow::{bail, ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};

/// Keys and values of one section, with the keys in lower case
type Section = Vec<(String, String)>;

pub fn is_config(text: &str) -> bool {
    lines(text).any(|line| line.eq_ignore_ascii_case("[interface]"))
}

/// Every peer with an endpoint is a server of its own.
///
/// Commands (`PostUp`) are never run. `DNS`, `AllowedIPs` and `Table` are about the network of
/// the whole computer; here the settings and the active route decide about that.
pub fn parse(text: &str) -> Result<Vec<Result<ProfileItem>>> {
    let mut interface = Section::new();
    let mut peers: Vec<Section> = Vec::new();
    let mut section: Option<&mut Section> = None;
    for line in lines(text) {
        if line.eq_ignore_ascii_case("[interface]") {
            section = Some(&mut interface);
        } else if line.eq_ignore_ascii_case("[peer]") {
            peers.push(Section::new());
            section = peers.last_mut();
        } else if line.starts_with('[') {
            section = None;
        } else if let (Some(section), Some((key, value))) = (&mut section, line.split_once('=')) {
            let value = value.trim();
            if !value.is_empty() {
                section.push((key.trim().to_lowercase(), value.to_string()));
            }
        }
    }
    ensure!(!peers.is_empty(), "The WireGuard file has no [Peer]");
    refuse_amnezia(&interface)?;
    Ok(peers.iter().map(|peer| server(&interface, peer)).collect())
}

/// Lines without comments. Terminals send pasted line breaks as \r.
fn lines(text: &str) -> impl Iterator<Item = &str> {
    text.trim_start_matches('\u{feff}')
        .split(['\n', '\r'])
        .map(|line| line.split('#').next().unwrap_or_default().trim())
        .filter(|line| !line.is_empty())
}

fn server(interface: &Section, peer: &Section) -> Result<ProfileItem> {
    let endpoint = get(peer, "endpoint")
        .context("A WireGuard [Peer] has no Endpoint, so there is nothing to connect to")?;
    let (address, port) =
        parse_host_port(endpoint).with_context(|| format!("Invalid Endpoint '{}'", endpoint))?;

    let mut profile = ProfileItem::new(ConfigType::WireGuard, address, port);
    profile.password = key(interface, "PrivateKey")?.context("PrivateKey is missing")?;
    profile.public_key = Some(key(peer, "PublicKey")?.context("PublicKey is missing")?);
    profile.wg_preshared_key = key(peer, "PresharedKey")?;
    // May be given several times
    let addresses: Vec<&str> = interface
        .iter()
        .filter(|(key, _)| key == "address")
        .map(|(_, value)| value.as_str())
        .collect();
    ensure!(!addresses.is_empty(), "Address is missing");
    profile.wg_address = Some(addresses.join(","));
    profile.wg_mtu = number(interface, "MTU")?;
    profile.wg_keepalive = match get(peer, "persistentkeepalive") {
        Some("off" | "0") => None,
        _ => number(peer, "PersistentKeepalive")?,
    };
    // Not part of WireGuard, but tools for Cloudflare WARP write it
    profile.wg_reserved = get(peer, "reserved")
        .or_else(|| get(interface, "reserved"))
        .map(|bytes| bytes.trim_matches(['[', ']']).to_string());
    Ok(profile)
}

/// AmneziaWG files look the same, but no core speaks its changed packets. Junk packets (`Jc`)
/// alone are harmless, a normal server ignores them.
fn refuse_amnezia(interface: &Section) -> Result<()> {
    let differs = |key: &str, normal: &str| get(interface, key).is_some_and(|v| v != normal);
    let sizes = ["s1", "s2", "s3", "s4"].iter().any(|key| differs(key, "0"));
    let headers = [("h1", "1"), ("h2", "2"), ("h3", "3"), ("h4", "4")];
    if sizes || headers.iter().any(|(key, normal)| differs(key, normal)) {
        bail!("This is an AmneziaWG file. The cores only support normal WireGuard");
    }
    Ok(())
}

fn get<'a>(section: &'a Section, key: &str) -> Option<&'a str> {
    let found = section.iter().find(|(name, _)| name == key);
    found.map(|(_, value)| value.as_str())
}

/// The value itself is a secret, so errors do not repeat it.
fn key(section: &Section, name: &str) -> Result<Option<String>> {
    let Some(value) = get(section, &name.to_lowercase()) else {
        return Ok(None);
    };
    let is_valid = STANDARD.decode(value).is_ok_and(|bytes| bytes.len() == 32);
    ensure!(is_valid, "{} is not a valid WireGuard key", name);
    Ok(Some(value.to_string()))
}

fn number<T: std::str::FromStr>(section: &Section, name: &str) -> Result<Option<T>> {
    get(section, &name.to_lowercase())
        .map(|value| value.parse().ok())
        .map(|parsed| parsed.with_context(|| format!("Invalid {}", name)))
        .transpose()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::config_parser::parse_file;
    use crate::services::share_link;

    const PRIVATE: &str = "yAnz5TF+lXXJte14tji3zlMNq+hd2rYUIgJBgB3fBmk=";
    const PUBLIC: &str = "xTIBA5rboUvnH4htodjb6e697QjLERt1NAB4mZqp8Dg=";

    fn full() -> String {
        format!(
            "# from https://vpn.example\n[Interface]\nPrivateKey = {PRIVATE}\n\
             Address = 10.8.0.2/24\naddress=fd00::2/64 # second\nDNS = 1.1.1.1\nMTU = 1420\n\
             PostUp = iptables -A FORWARD\n\n[Peer]\nPublicKey={PUBLIC}\nPresharedKey = {PUBLIC}\n\
             AllowedIPs = 0.0.0.0/0, ::/0\nEndpoint = vpn.example:51820\nPersistentKeepalive = 25\n"
        )
    }

    #[test]
    fn a_file_becomes_a_server_with_the_name_of_the_file() {
        for end in ["\n", "\r\n", "\r"] {
            let text = full().replace('\n', end);
            let result = parse_file(&text, "/etc/wireguard/Office.conf", &[]);
            assert_eq!(result.errors, Vec::<String>::new());
            let server = &result.imported[0];
            assert_eq!(server.remarks, "Office");
            assert_eq!(server.config_type, ConfigType::WireGuard);
            assert_eq!(
                (server.address.as_str(), server.port),
                ("vpn.example", 51820)
            );
            assert_eq!(server.password, PRIVATE);
            assert_eq!(server.public_key.as_deref(), Some(PUBLIC));
            assert_eq!(server.wg_preshared_key.as_deref(), Some(PUBLIC));
            assert_eq!(server.wg_address.as_deref(), Some("10.8.0.2/24,fd00::2/64"));
            assert_eq!((server.wg_mtu, server.wg_keepalive), (Some(1420), Some(25)));

            let link = share_link::to_link(server).unwrap();
            assert!(share_link::parse(&link).unwrap().same_endpoint(server));
            let again = parse_file(&text, "", &result.imported);
            assert_eq!(again.duplicates.len(), 1);
        }
    }

    #[test]
    fn every_peer_with_an_endpoint_is_a_server() {
        let text = full()
            + &format!("[Peer]\nPublicKey = {PUBLIC}\nEndpoint = [2001:db8::1]:1\n")
            + &format!("[Peer]\nPublicKey = {PUBLIC}\nAllowedIPs = 10.8.0.3/32\n");
        let result = parse_file(&text, "wg0.conf", &[]);
        let names: Vec<_> = result.imported.iter().map(|s| s.remarks.as_str()).collect();
        assert_eq!(names, ["wg0 (vpn.example)", "wg0 (2001:db8::1)"]);
        assert_eq!(result.errors.len(), 1);
    }

    #[test]
    fn unusable_files_are_refused_without_showing_keys() {
        for (from, to, reason) in [
            (PRIVATE, "c2hvcnQ=", "PrivateKey is not a valid"),
            ("PrivateKey", "#", "PrivateKey is missing"),
            ("Endpoint", "#", "no Endpoint"),
            ("vpn.example:51820", "vpn.example", "Invalid Endpoint"),
            ("[Peer]", "[Other]", "no [Peer]"),
            ("MTU = 1420", "S1 = 15\nH1 = 1234", "AmneziaWG"),
            ("MTU = 1420", "MTU = big", "Invalid MTU"),
        ] {
            let result = parse_file(&full().replace(from, to), "", &[]);
            assert!(result.imported.is_empty(), "{reason}");
            assert!(result.errors[0].contains(reason), "{:?}", result.errors);
            assert!(!result.errors[0].contains("c2hvcnQ="));
        }
        let junk_only = full().replace("MTU = 1420", "Jc = 4\nS1 = 0\nH1 = 1");
        assert_eq!(parse_file(&junk_only, "", &[]).imported.len(), 1);
    }
}
