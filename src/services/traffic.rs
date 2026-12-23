use crate::models::profile::CoreType;
use anyhow::Result;

/// Upload and download totals of the running core in bytes.
pub async fn totals(client: &reqwest::Client, core: CoreType, port: u16) -> Result<(u64, u64)> {
    let path = match core {
        CoreType::Singbox => "connections",
        _ => "debug/vars",
    };
    let url = format!("http://127.0.0.1:{}/{}", port, path);
    let json: serde_json::Value = client.get(url).send().await?.json().await?;
    Ok(parse_traffic(core, &json))
}

fn parse_traffic(core: CoreType, json: &serde_json::Value) -> (u64, u64) {
    let number = |v: &serde_json::Value| v.as_u64().unwrap_or(0);
    if core == CoreType::Singbox {
        return (number(&json["uploadTotal"]), number(&json["downloadTotal"]));
    }
    let outbounds = json["stats"]["outbound"].as_object();
    outbounds
        .into_iter()
        .flatten()
        .filter(|(tag, _)| tag.starts_with("proxy"))
        .fold((0, 0), |(up, down), (_, v)| {
            (up + number(&v["uplink"]), down + number(&v["downlink"]))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn traffic_is_read_from_both_cores() {
        let xray = serde_json::json!({"stats": {"outbound": {
            "proxy-0": {"uplink": 1, "downlink": 10},
            "proxy-1": {"uplink": 2, "downlink": 20},
            "direct": {"uplink": 100, "downlink": 100},
        }}});
        assert_eq!(parse_traffic(CoreType::Xray, &xray), (3, 30));
        let singbox = serde_json::json!({"uploadTotal": 5, "downloadTotal": 6});
        assert_eq!(parse_traffic(CoreType::Singbox, &singbox), (5, 6));
        assert_eq!(
            parse_traffic(CoreType::Xray, &serde_json::json!({})),
            (0, 0)
        );
    }
}
