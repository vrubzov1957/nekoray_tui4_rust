use neko_domain::ImportFormat;

#[must_use]
pub fn detect_format(input: &str) -> ImportFormat {
    let trimmed = input.trim();
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("happ://") {
        return ImportFormat::Happ;
    }
    if lower.starts_with("vpn://") || lower.starts_with("amnezia://") {
        return ImportFormat::Amnezia;
    }
    if lower.starts_with("vless://")
        || lower.starts_with("vmess://")
        || lower.starts_with("ss://")
        || lower.starts_with("trojan://")
        || lower.starts_with("socks://")
        || lower.starts_with("socks5://")
        || lower.starts_with("socks4://")
        || lower.starts_with("socks4a://")
        || lower.starts_with("tuic://")
        || lower.starts_with("hy2://")
        || lower.starts_with("hysteria2://")
        || lower.starts_with("hysteria://")
        || lower.starts_with("wireguard://")
    {
        return ImportFormat::Uri;
    }
    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        if lower.contains("\"outbounds\"")
            && (lower.contains("\"type\"") || lower.contains("\"settings\""))
        {
            if lower.contains("\"streamsettings\"") || lower.contains("\"vnext\"") {
                return ImportFormat::XrayJson;
            }
            return ImportFormat::SingBoxJson;
        }
        return ImportFormat::NekoJson;
    }
    if lower.contains("proxies:") || lower.contains("proxy-providers:") {
        return ImportFormat::ClashYaml;
    }
    if trimmed.lines().any(|line| {
        let l = line.trim().to_ascii_lowercase();
        [
            "vless://",
            "vmess://",
            "ss://",
            "trojan://",
            "socks://",
            "socks5://",
            "socks4://",
            "socks4a://",
            "tuic://",
            "hy2://",
            "hysteria2://",
            "hysteria://",
            "wireguard://",
        ]
        .iter()
        .any(|p| l.starts_with(p))
    }) {
        return ImportFormat::Mixed;
    }
    ImportFormat::Base64
}
