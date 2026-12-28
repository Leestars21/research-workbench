//! Classify inherited hints without claiming they are the CLI's effective connection.
//! Claude Code can replace these values with its own settings when it starts.
use serde_json::{json, Value};
use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream},
    time::{Duration, Instant},
};
use url::{Host, Url};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EndpointKind {
    CliDefault,
    Official,
    CustomLoopback,
    CustomRemote,
    Invalid,
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct EndpointHint {
    pub(crate) kind: EndpointKind,
    // The realm separates sessions, without retaining an address, path or credential.
    pub(crate) realm: Option<String>,
    local_addresses: Vec<SocketAddr>,
}

impl EndpointHint {
    pub(crate) fn from_environment() -> Self {
        match std::env::var_os("ANTHROPIC_BASE_URL") {
            None => Self::from_value(None),
            Some(value) => value
                .to_str()
                .map(|value| Self::from_value(Some(value)))
                .unwrap_or_else(Self::invalid),
        }
    }

    fn invalid() -> Self {
        Self {
            kind: EndpointKind::Invalid,
            realm: Some("invalid-endpoint".into()),
            local_addresses: Vec::new(),
        }
    }

    fn from_value(value: Option<&str>) -> Self {
        let Some(value) = value else {
            return Self {
                kind: EndpointKind::CliDefault,
                realm: None,
                local_addresses: Vec::new(),
            };
        };
        if value.is_empty()
            || value.len() > 4096
            || value
                .chars()
                .any(|character| character.is_control() || character.is_whitespace())
        {
            return Self::invalid();
        }
        let Ok(url) = Url::parse(value) else {
            return Self::invalid();
        };
        if !matches!(url.scheme(), "http" | "https")
            || url.host().is_none()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Self::invalid();
        }
        let Some(port) = url.port_or_known_default() else {
            return Self::invalid();
        };
        if port == 0 {
            return Self::invalid();
        }
        if url.scheme() == "https"
            && url.host_str() == Some("api.anthropic.com")
            && port == 443
            && url.path() == "/"
        {
            // The explicit official address shares the original default session namespace.
            return Self {
                kind: EndpointKind::Official,
                realm: None,
                local_addresses: Vec::new(),
            };
        }
        let local_addresses = match url.host().unwrap() {
            Host::Ipv4(ip) if ip.is_loopback() => vec![SocketAddr::new(IpAddr::V4(ip), port)],
            Host::Ipv6(ip)
                if ip.is_loopback() || ip.to_ipv4_mapped().is_some_and(|ip| ip.is_loopback()) =>
            {
                vec![SocketAddr::new(IpAddr::V6(ip), port)]
            }
            Host::Domain(host) if host.trim_end_matches('.') == "localhost" => vec![
                SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port),
                SocketAddr::new(IpAddr::V6(Ipv6Addr::LOCALHOST), port),
            ],
            _ => Vec::new(),
        };
        let fingerprint = url
            .as_str()
            .as_bytes()
            .iter()
            .fold(0xcbf29ce484222325u64, |hash, byte| {
                (hash ^ u64::from(*byte)).wrapping_mul(0x100000001b3)
            });
        Self {
            kind: if local_addresses.is_empty() {
                EndpointKind::CustomRemote
            } else {
                EndpointKind::CustomLoopback
            },
            realm: Some(format!("custom-endpoint-v1/{fingerprint:016x}")),
            local_addresses,
        }
    }

    pub(crate) fn observe(&self) -> EndpointObservation {
        let reachability = match self.kind {
            EndpointKind::Invalid => "invalid",
            EndpointKind::CustomLoopback => {
                if self.local_addresses.iter().any(|address| {
                    TcpStream::connect_timeout(address, Duration::from_millis(180)).is_ok()
                }) {
                    "reachable"
                } else {
                    "unreachable"
                }
            }
            _ => "not-probed",
        };
        EndpointObservation {
            kind: self.kind,
            reachability,
            checked_at: Instant::now(),
        }
    }
}

pub(crate) struct EndpointObservation {
    pub(crate) kind: EndpointKind,
    pub(crate) reachability: &'static str,
    pub(crate) checked_at: Instant,
}

impl EndpointObservation {
    pub(crate) fn snapshot(&self) -> Value {
        json!({
            "kind":match self.kind {
                EndpointKind::CliDefault=>"cli-default",
                EndpointKind::Official=>"official-endpoint",
                EndpointKind::CustomLoopback=>"custom-loopback",
                EndpointKind::CustomRemote=>"custom-remote",
                EndpointKind::Invalid=>"invalid",
            },
            "source":if self.kind==EndpointKind::CliDefault{"cli-default"}else{"process-environment"},
            "appliesTo":"workbench-parent-process",
            "effectiveEndpointConfirmed":false,
            "overrideDetected":self.kind!=EndpointKind::CliDefault,
            "reachability":self.reachability,
            "evidence":if self.kind==EndpointKind::CustomLoopback{"loopback-tcp-only"}else{"configuration-classification-only"},
            "inferenceVerified":false
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn classification_separates_default_official_and_custom_addresses() {
        assert_eq!(
            EndpointHint::from_value(None).kind,
            EndpointKind::CliDefault
        );
        for value in [
            "https://api.anthropic.com",
            "https://API.ANTHROPIC.COM:443/",
        ] {
            let hint = EndpointHint::from_value(Some(value));
            assert_eq!(hint.kind, EndpointKind::Official);
            assert!(hint.realm.is_none());
        }
        for value in [
            "http://127.0.0.1:4321/v1",
            "https://[::1]:4321",
            "http://localhost:4321",
        ] {
            assert_eq!(
                EndpointHint::from_value(Some(value)).kind,
                EndpointKind::CustomLoopback
            );
        }
        for value in [
            "http://api.anthropic.com",
            "https://api.anthropic.com/v1",
            "https://localhost.example.invalid",
            "https://192.0.2.1",
            "https://example.invalid",
        ] {
            assert_eq!(
                EndpointHint::from_value(Some(value)).kind,
                EndpointKind::CustomRemote
            );
        }
    }

    #[test]
    fn invalid_or_credential_bearing_addresses_are_never_echoed_or_probed() {
        for value in [
            "",
            "not a url",
            "file:///private",
            "http://127.0.0.1:0",
            "http://user:fixture-secret@localhost:1234/private?token=fixture-key",
            "https://example.invalid/?token=fixture-key",
            "https://example.invalid/#private",
        ] {
            let hint = EndpointHint::from_value(Some(value));
            assert_eq!(hint.kind, EndpointKind::Invalid);
            let observation = hint.observe();
            assert_eq!(observation.snapshot()["effectiveEndpointConfirmed"], false);
            let encoded = observation.snapshot().to_string();
            for private in [
                "fixture-secret",
                "fixture-key",
                "example.invalid",
                "private",
                "1234",
            ] {
                assert!(!encoded.contains(private));
            }
        }
    }

    #[test]
    fn local_probe_detects_service_recovery_and_loss_without_model_requests() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let address = listener.local_addr().unwrap();
        let hint = EndpointHint::from_value(Some(&format!("http://{address}/private-path")));
        assert_eq!(hint.observe().reachability, "reachable");
        drop(listener);
        let observation = hint.observe();
        assert_eq!(observation.reachability, "unreachable");
        assert_eq!(observation.snapshot()["effectiveEndpointConfirmed"], false);
        let _restored = TcpListener::bind(address).unwrap();
        assert_eq!(hint.observe().reachability, "reachable");
        assert!(!hint
            .observe()
            .snapshot()
            .to_string()
            .contains("private-path"));
    }

    #[test]
    fn namespace_realm_distinguishes_custom_targets_without_containing_them() {
        let first = EndpointHint::from_value(Some("http://127.0.0.1:4321/private"));
        let other = EndpointHint::from_value(Some("http://127.0.0.1:4322/private"));
        assert_ne!(first.realm, other.realm);
        assert_eq!(
            first.realm,
            EndpointHint::from_value(Some("http://127.0.0.1:4321/private")).realm
        );
        assert!(!first.realm.unwrap().contains("127.0.0.1"));
        let remote = EndpointHint::from_value(Some("https://example.invalid/private"));
        assert_eq!(remote.observe().reachability, "not-probed");
    }
}
