//! One platform-neutral outbound gate for buffered and streaming HTTP.
use crate::media::LeaseScope;
use bgx_adapter_v2_ports::wire::host::HostError;
use bgx_adapter_v2_validator::package::VerifiedPackage;
use ipnet::IpNet;
use serde_json::{json, Value};
use std::net::{IpAddr, SocketAddr};
use tokio_util::sync::CancellationToken;
use url::Url;
pub type Result<T> = std::result::Result<T, HostError>;
pub(crate) fn error(code: &str, message: &str) -> HostError {
    serde_json::from_value(json!({"code":code,"message":message})).expect("public host error")
}
pub(crate) fn protocol() -> &'static Value {
    static VALUE: std::sync::OnceLock<Value> = std::sync::OnceLock::new();
    VALUE.get_or_init(|| {
        serde_json::from_str(include_str!(
            "../../../protocol/vendor-adapter-protocol.json"
        ))
        .expect("public protocol")
    })
}
#[derive(Clone)]
pub struct DevelopmentNetworkGrant {
    pub origins: Vec<String>,
    pub allow_private: bool,
    pub allow_embedded_authorization: bool,
    pub denied_hosts: Vec<String>,
    pub denied_networks: Vec<IpNet>,
}
#[derive(Clone)]
pub struct NetworkPolicy {
    scope: LeaseScope,
    origins: Vec<String>,
    allow_private: bool,
    embedded_authorization: bool,
    active: CancellationToken,
    enabled: bool,
    denied_hosts: Vec<String>,
    denied_networks: Vec<IpNet>,
    auth_modes: Vec<String>,
    opaque_file_upload_names: bool,
    jwt_host_time: bool,
    derived_hmac_credential: bool,
}
pub struct Destination {
    pub url: Url,
    pub addresses: Vec<SocketAddr>,
    pub origin: String,
}
pub fn host_matches(host: &str, pattern: &str) -> bool {
    let host = host.to_ascii_lowercase();
    let pattern = pattern.to_ascii_lowercase();
    if let Some(suffix) = pattern.strip_prefix("*.") {
        host == suffix || host.ends_with(&format!(".{suffix}"))
    } else {
        host == pattern
    }
}
pub fn protected_header(name: &str) -> bool {
    protocol()["security"]["protectedHeaders"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v.as_str().is_some_and(|s| s.eq_ignore_ascii_case(name)))
}
pub fn parse_url(raw: &str) -> Result<Url> {
    let url = Url::parse(raw).map_err(|_| error("PERMISSION_DENIED", "Outbound URL is invalid"))?;
    if !matches!(url.scheme(), "https" | "http")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        return Err(error(
            "PERMISSION_DENIED",
            "Outbound URL scheme, authority or fragment is forbidden",
        ));
    }
    Ok(url)
}
impl NetworkPolicy {
    pub fn new(
        package: &VerifiedPackage,
        scope: LeaseScope,
        grant: DevelopmentNetworkGrant,
        network_enabled: bool,
    ) -> Result<Self> {
        if package.identity() != &scope.package
            || scope.binding_id.is_empty()
            || scope.request_id.is_empty()
        {
            return Err(error(
                "PERMISSION_DENIED",
                "Network scope does not match the verified package",
            ));
        }
        let caps = &package.manifest()["requestedCapabilities"];
        let policy = caps["endpointPolicy"].as_array().unwrap();
        let configurable = policy.iter().any(|v| v == "userConfigurable");
        let static_hosts = policy.iter().any(|v| v == "staticHosts");
        let mut origins = vec![];
        for origin in grant.origins {
            let url = parse_url(&origin)?;
            if url.path() != "/" || url.query().is_some() {
                return Err(error(
                    "INVALID_INPUT",
                    "Development network grants must name an exact origin",
                ));
            }
            if !configurable
                && !(static_hosts
                    && caps["networkHosts"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|v| host_matches(url.host_str().unwrap(), v.as_str().unwrap())))
            {
                return Err(error(
                    "PERMISSION_DENIED",
                    "Development destination was not requested by the manifest",
                ));
            }
            origins.push(url.origin().ascii_serialization());
        }
        let allow_private = grant.allow_private
            && caps["allowPrivateNetwork"] == true
            && policy.iter().any(|v| v == "allowPrivateNetwork");
        let embedded_authorization = grant.allow_embedded_authorization
            && !package.is_trusted()
            && package.identity().plugin_id.starts_with("local.")
            && caps["embeddedHeaders"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v == "authorization");
        Ok(Self {
            scope,
            opaque_file_upload_names: package
                .enabled_features()
                .contains("opaque-file-upload-name-v1"),
            jwt_host_time: package.enabled_features().contains("jwt-host-time-v1"),
            derived_hmac_credential: package
                .enabled_features()
                .contains("derived-hmac-credential-v1"),
            origins,
            allow_private,
            embedded_authorization,
            active: CancellationToken::new(),
            enabled: network_enabled,
            denied_hosts: grant.denied_hosts,
            denied_networks: grant.denied_networks,
            auth_modes: caps["auth"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap().into())
                .collect(),
        })
    }
    pub fn scope(&self) -> &LeaseScope {
        &self.scope
    }
    pub(crate) fn permits_opaque_file_upload_names(&self) -> bool {
        self.opaque_file_upload_names
    }
    pub(crate) fn permits_jwt_host_time(&self) -> bool {
        self.jwt_host_time
    }

    pub(crate) fn permits_derived_hmac_credential(&self) -> bool {
        self.derived_hmac_credential
    }
    pub fn auth_modes(&self) -> &[String] {
        &self.auth_modes
    }
    pub fn origins(&self) -> &[String] {
        &self.origins
    }
    pub fn permits_embedded_authorization(&self) -> bool {
        self.embedded_authorization
    }
    pub fn revoke(&self) {
        self.active.cancel();
    }
    pub async fn revoked(&self) {
        self.active.cancelled().await
    }
    pub fn check(&self, scope: &LeaseScope) -> Result<()> {
        if scope != &self.scope || self.active.is_cancelled() || !self.enabled {
            return Err(error(
                "PERMISSION_DENIED",
                "Network permission is unavailable for this live request",
            ));
        }
        Ok(())
    }
    pub fn check_url(
        &self,
        scope: &LeaseScope,
        raw: &str,
        addresses: &[IpAddr],
    ) -> Result<Destination> {
        self.check(scope)?;
        let url = parse_url(raw)?;
        let origin = url.origin().ascii_serialization();
        let host = url.host_str().unwrap();
        if !self.origins.contains(&origin)
            || self.denied_hosts.iter().any(|p| host_matches(host, p))
            || addresses.is_empty()
        {
            return Err(error(
                "PERMISSION_DENIED",
                "Outbound origin, host or DNS result is not authorized",
            ));
        }
        let normalize = |ip: IpAddr| match ip {
            IpAddr::V6(v) => v.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(IpAddr::V6(v)),
            ip => ip,
        };
        let mut all_private = true;
        for ip in addresses.iter().copied().map(normalize) {
            let within = |name: &str| {
                protocol()["security"][name]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|v| {
                        v.as_str()
                            .unwrap()
                            .parse::<IpNet>()
                            .expect("public CIDR")
                            .contains(&ip)
                    })
            };
            if within("alwaysDeniedNetworks")
                || self.denied_networks.iter().any(|n| n.contains(&ip))
            {
                return Err(error(
                    "PERMISSION_DENIED",
                    "Outbound address belongs to a forbidden network",
                ));
            }
            let private = within("privateNetworks");
            all_private &= private;
            if private && !self.allow_private {
                return Err(error(
                    "PERMISSION_DENIED",
                    "Private network access was not explicitly granted",
                ));
            }
        }
        if url.scheme() == "http" && (!self.allow_private || !all_private) {
            return Err(error(
                "PERMISSION_DENIED",
                "Plain HTTP is only permitted on explicitly granted private networks",
            ));
        }
        let port = url
            .port_or_known_default()
            .ok_or_else(|| error("PERMISSION_DENIED", "Outbound port is unavailable"))?;
        Ok(Destination {
            url,
            origin,
            addresses: addresses
                .iter()
                .map(|ip| SocketAddr::new(*ip, port))
                .collect(),
        })
    }
    // Only the broker may use this after matching the entire URL in this lease.
    // Never extend the original policy, including when resolution fails.
    pub(crate) async fn resolve_result_link(&self, raw: &str) -> Result<Destination> {
        let url = parse_url(raw)?;
        if url.scheme() != "https" || url.port_or_known_default() != Some(443) {
            return Err(error("PERMISSION_DENIED", "Invalid media destination"));
        }
        let mut restricted = self.clone();
        restricted.allow_private = false;
        restricted.origins = vec![url.origin().ascii_serialization()];
        restricted.resolve(self.scope(), raw).await
    }

    pub async fn resolve(&self, scope: &LeaseScope, raw: &str) -> Result<Destination> {
        self.check(scope)?;
        let url = parse_url(raw)?;
        // Reject the origin before DNS, then screen EVERY answer and pin exactly
        // those addresses in reqwest. DNS is never repeated by the HTTP client.
        if !self.origins.contains(&url.origin().ascii_serialization()) {
            return Err(error(
                "PERMISSION_DENIED",
                "Outbound origin has no development grant",
            ));
        }
        let port = url
            .port_or_known_default()
            .ok_or_else(|| error("PERMISSION_DENIED", "Outbound port is invalid"))?;
        let ips = match url.host().unwrap() {
            url::Host::Ipv4(ip) => vec![IpAddr::V4(ip)],
            url::Host::Ipv6(ip) => vec![IpAddr::V6(ip)],
            url::Host::Domain(host) => {
                resolve_domain_with(
                    || self.check(scope),
                    || tokio::net::lookup_host((host, port)),
                    &url.origin().ascii_serialization(),
                )
                .await?
            }
        };
        self.check_url(scope, raw, &ips)
    }
}

const DNS_RETRY_BACKOFFS_MS: [u64; 2] = [150, 400];

fn is_transient_dns_error(cause: &std::io::Error) -> bool {
    // Windows WSATRY_AGAIN (11002) is a transient DNS lookup failure common under concurrent bursts.
    if cause.raw_os_error() == Some(11002) {
        return true;
    }
    if matches!(
        cause.kind(),
        std::io::ErrorKind::TimedOut
            | std::io::ErrorKind::Interrupted
            | std::io::ErrorKind::WouldBlock
    ) {
        return true;
    }
    let text = cause.to_string().to_ascii_lowercase();
    text.contains("temporary failure in name resolution") || text.contains("try again")
}

/// Bounded pre-connect DNS retry. Runs strictly before any TCP socket or HTTP request is created.
async fn resolve_domain_with<F, Fut, I>(
    check_scope: impl Fn() -> Result<()>,
    mut lookup: F,
    origin: &str,
) -> Result<Vec<IpAddr>>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = std::io::Result<I>>,
    I: IntoIterator<Item = SocketAddr>,
{
    let mut attempt = 0usize;
    loop {
        check_scope()?;
        match lookup().await {
            Ok(addrs) => return Ok(addrs.into_iter().map(|a| a.ip()).collect()),
            Err(cause) => {
                if let Some(&delay_ms) = is_transient_dns_error(&cause)
                    .then(|| DNS_RETRY_BACKOFFS_MS.get(attempt))
                    .flatten()
                {
                    attempt += 1;
                    tokio::time::sleep(std::time::Duration::from_millis(delay_ms)).await;
                    continue;
                }
                return Err(error(
                    "RESOURCE_UNAVAILABLE",
                    &format!(
                        "Outbound DNS resolution failed; test address: {origin}/; system error: {cause}"
                    ),
                ));
            }
        }
    }
}
/// Audit metadata deliberately excludes URL paths/query, header values, bodies,
/// credential IDs, signatures and upstream error strings.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HttpAudit {
    pub method: String,
    pub scheme: String,
    pub host: String,
    pub port: u16,
    pub status: Option<u16>,
    pub outcome: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub managed_recovery_route: Option<Value>,
}
impl HttpAudit {
    pub fn new(method: &str, url: &Url) -> Self {
        Self {
            method: method.into(),
            scheme: url.scheme().into(),
            host: url.host_str().unwrap_or("").into(),
            port: url.port_or_known_default().unwrap_or(0),
            status: None,
            outcome: "started".into(),
            managed_recovery_route: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[tokio::test]
    async fn result_links_are_public_only_and_do_not_extend_the_lease() {
        let mut policy = NetworkPolicy {
            scope: LeaseScope {
                package: bgx_adapter_v2_validator::identity::PackageIdentity {
                    plugin_id: "local.media".into(),
                    version: "1.0.0".into(),
                    digest: "a".repeat(64),
                },
                binding_id: "binding".into(),
                request_id: "query".into(),
            },
            origins: vec!["https://api.example".into()],
            allow_private: true,
            embedded_authorization: false,
            active: CancellationToken::new(),
            enabled: true,
            denied_hosts: vec![],
            denied_networks: vec![],
            auth_modes: vec![],
            opaque_file_upload_names: false,
            jwt_host_time: false,
            derived_hmac_credential: false,
        };
        // Literal addresses exercise resolution without sending a network request.
        let public = "https://1.1.1.1/result";
        assert!(policy.resolve_result_link(public).await.is_ok());
        assert!(policy.resolve(policy.scope(), public).await.is_err());
        for blocked in [
            "https://127.0.0.1/result",
            "https://10.0.0.1/result",
            "https://[::1]/result",
            "https://169.254.169.254/result",
            "http://1.1.1.1/result",
            "https://1.1.1.1:8443/result",
            "https://key@1.1.1.1/result",
        ] {
            assert!(
                policy.resolve_result_link(blocked).await.is_err(),
                "{blocked}"
            );
        }
        policy.denied_hosts.push("1.1.1.1".into());
        assert!(policy.resolve_result_link(public).await.is_err());
        policy.denied_hosts.clear();
        policy.active.cancel();
        assert!(policy.resolve_result_link(public).await.is_err());
    }

    #[test]
    fn transient_dns_classifier_matches_wsatry_again_and_timeout_only() {
        assert!(is_transient_dns_error(&std::io::Error::from_raw_os_error(
            11002
        )));
        assert!(is_transient_dns_error(&std::io::Error::new(
            std::io::ErrorKind::TimedOut,
            "timed out",
        )));
        assert!(is_transient_dns_error(&std::io::Error::other(
            "failed to lookup address information: Temporary failure in name resolution",
        )));
        assert!(!is_transient_dns_error(&std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "denied",
        )));
        assert!(!is_transient_dns_error(&std::io::Error::other(
            "no such host is known",
        )));
    }

    #[tokio::test]
    async fn resolve_domain_retries_transient_dns_error_and_succeeds() {
        let attempts = AtomicUsize::new(0);
        let ips = resolve_domain_with(
            || Ok(()),
            || {
                let n = attempts.fetch_add(1, Ordering::SeqCst);
                async move {
                    if n < 2 {
                        Err(std::io::Error::from_raw_os_error(11002))
                    } else {
                        Ok(vec![SocketAddr::from(([1, 1, 1, 1], 443))])
                    }
                }
            },
            "https://www.runninghub.cn",
        )
        .await
        .expect("third attempt succeeds");
        assert_eq!(attempts.load(Ordering::SeqCst), 3);
        assert_eq!(ips, vec![IpAddr::from([1, 1, 1, 1])]);
    }

    #[tokio::test]
    async fn resolve_domain_does_not_retry_non_transient_dns_error() {
        let attempts = AtomicUsize::new(0);
        let err = resolve_domain_with(
            || Ok(()),
            || {
                attempts.fetch_add(1, Ordering::SeqCst);
                async { Err::<Vec<SocketAddr>, _>(std::io::Error::other("no such host is known")) }
            },
            "https://nonexistent.invalid",
        )
        .await
        .unwrap_err();
        assert_eq!(attempts.load(Ordering::SeqCst), 1);
        assert!(err.r#message.contains(
            "Outbound DNS resolution failed; test address: https://nonexistent.invalid/;"
        ));
    }
}
