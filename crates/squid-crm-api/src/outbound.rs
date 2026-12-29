//! Guard for requests the server makes on a workspace's behalf (HTTP jobs
//! and webhooks). A workspace admin chooses the URL, so it must not reach
//! this host's loopback, the private network or a cloud metadata address.
//!
//! Checking the URL's host string is not enough: a public name can resolve
//! to a private address, and a redirect can point anywhere. So the client
//! resolves names through [`GuardedResolver`], which drops blocked
//! addresses, and follows no redirects. IP-literal hosts never reach a
//! resolver, so [`url_allowed`] checks those before sending.

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use reqwest::dns::{Addrs, Name, Resolve, Resolving};

/// Who may be reached: `allow_private` lifts the guard entirely (tests, or
/// a deployment that calls its own network on purpose); `allowed_hosts`
/// lifts it for those names only.
#[derive(Clone, Debug, Default)]
pub(crate) struct OutboundPolicy {
    pub allow_private: bool,
    pub allowed_hosts: Vec<String>,
}

impl OutboundPolicy {
    pub(crate) fn from_config(config: &squid_crm_core::config::Config) -> Self {
        Self {
            allow_private: config.http_job_allow_private,
            allowed_hosts: config.http_job_allowed_hosts.clone(),
        }
    }

    fn trusts(&self, host: &str) -> bool {
        self.allow_private
            || self
                .allowed_hosts
                .iter()
                .any(|allowed| allowed.eq_ignore_ascii_case(host))
    }
}

/// An address no outbound request may reach unless the policy allows it.
pub(crate) fn is_blocked_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, ..] = ip.octets();
            ip.is_private()
                || ip.is_loopback()
                || ip.is_link_local()
                || ip.is_unspecified()
                || ip.is_broadcast()
                || ip.is_multicast()
                || a == 0
                || (a == 100 && (64..128).contains(&b)) // shared address space
        }
        IpAddr::V6(ip) => {
            if let Some(v4) = ip.to_ipv4_mapped() {
                return is_blocked_ip(IpAddr::V4(v4));
            }
            ip.is_loopback()
                || ip.is_unspecified()
                || ip.is_unique_local()
                || ip.is_unicast_link_local()
                || ip.is_multicast()
        }
    }
}

/// Scheme and literal-host check for a URL, before any request is made.
pub(crate) fn url_allowed(url: &str, policy: &OutboundPolicy) -> bool {
    let Ok(parsed) = reqwest::Url::parse(url) else {
        return false;
    };
    if !matches!(parsed.scheme(), "http" | "https") {
        return false;
    }
    let Some(host) = parsed.host_str() else {
        return false;
    };
    let host = host.trim_matches(['[', ']']).to_ascii_lowercase();
    if policy.trusts(&host) {
        return true;
    }
    if host == "localhost" || host.ends_with(".localhost") {
        return false;
    }
    match host.parse::<IpAddr>() {
        Ok(ip) => !is_blocked_ip(ip),
        Err(_) => true, // a name: checked again once resolved
    }
}

/// Resolves like the system resolver, then drops blocked addresses for
/// names the policy does not trust.
#[derive(Clone, Debug)]
struct GuardedResolver {
    policy: OutboundPolicy,
}

impl Resolve for GuardedResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let policy = self.policy.clone();
        Box::pin(async move {
            let host = name.as_str().to_string();
            let resolved = tokio::net::lookup_host((host.as_str(), 0)).await?;
            let trusted = policy.trusts(&host.to_ascii_lowercase());
            let allowed: Vec<SocketAddr> = resolved
                .filter(|addr| trusted || !is_blocked_ip(addr.ip()))
                .collect();
            if allowed.is_empty() {
                return Err(Box::new(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    format!("'{host}' resolves only to blocked addresses"),
                ))
                    as Box<dyn std::error::Error + Send + Sync>);
            }
            Ok(Box::new(allowed.into_iter()) as Addrs)
        })
    }
}

/// A client for outbound requests: guarded resolution, no redirects.
pub(crate) fn client(
    policy: &OutboundPolicy,
    timeout: Duration,
) -> reqwest::Result<reqwest::Client> {
    reqwest::Client::builder()
        .timeout(timeout)
        .redirect(reqwest::redirect::Policy::none())
        .dns_resolver(Arc::new(GuardedResolver {
            policy: policy.clone(),
        }))
        .build()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocked_addresses() {
        for ip in [
            "127.0.0.1",
            "10.0.0.1",
            "172.16.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "0.0.0.0",
            "100.64.0.1",
            "224.0.0.1",
            "::1",
            "fd00::1",
            "fe80::1",
            "::ffff:127.0.0.1",
            "::ffff:169.254.169.254",
        ] {
            assert!(is_blocked_ip(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["93.184.215.14", "8.8.8.8", "2606:4700::1111"] {
            assert!(!is_blocked_ip(ip.parse().unwrap()), "{ip}");
        }
    }

    #[tokio::test]
    async fn a_name_resolving_to_loopback_is_refused_at_connect_time() {
        // `localhost.` (trailing dot) slips past the string check but the
        // resolver still sees loopback.
        let policy = OutboundPolicy::default();
        assert!(url_allowed("http://localhost.:9/x", &policy));
        let err = client(&policy, Duration::from_secs(5))
            .unwrap()
            .get("http://localhost.:9/x")
            .send()
            .await
            .unwrap_err();
        assert!(
            err.is_connect() || err.to_string().contains("blocked"),
            "{err:?}"
        );
        let mut source = std::error::Error::source(&err);
        let mut saw_block = false;
        while let Some(inner) = source {
            saw_block |= inner.to_string().contains("blocked addresses");
            source = inner.source();
        }
        assert!(saw_block, "{err:?}");
    }

    #[tokio::test]
    async fn redirects_are_not_followed() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 1024];
            let _ = socket.read(&mut buf).await;
            let _ = socket
                .write_all(b"HTTP/1.1 302 Found\r\nLocation: http://169.254.169.254/latest\r\nContent-Length: 0\r\n\r\n")
                .await;
        });
        let policy = OutboundPolicy {
            allow_private: true,
            allowed_hosts: Vec::new(),
        };
        let response = client(&policy, Duration::from_secs(5))
            .unwrap()
            .get(format!("http://127.0.0.1:{port}/"))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 302);
    }
}
