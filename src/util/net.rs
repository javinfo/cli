/// Best-effort non-loopback IPv4 address for LAN usage hints.
pub fn lan_ip() -> String {
    local_ip_address::local_ip()
        .map(|ip| ip.to_string())
        .unwrap_or_else(|_| "localhost".into())
}
