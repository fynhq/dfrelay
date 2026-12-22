use super::*;

pub(super) fn parse_ss(uri: &str, source: &str) -> Result<Node, String> {
    let rest = strip_uri_scheme(uri, "ss")?;
    let (rest, name) = split_fragment(rest);
    let name = name
        .map(|name| decode_percent(&name))
        .filter(|name| !name.is_empty());
    let (rest, query) = split_query(rest);
    if query.split('&').any(|part| part.starts_with("plugin=")) {
        return Err("shadowsocks plugin is not supported".to_string());
    }

    let (userinfo, hostport) = if let Some((userinfo, hostport)) = rest.rsplit_once('@') {
        (userinfo.to_string(), hostport.to_string())
    } else {
        let decoded = decode_base64_text(rest).ok_or("invalid ss base64 payload")?;
        let (userinfo, hostport) = decoded
            .rsplit_once('@')
            .ok_or("invalid ss payload: missing host")?;
        (userinfo.to_string(), hostport.to_string())
    };

    let decoded_userinfo = if userinfo.contains(':') {
        decode_percent(&userinfo)
    } else {
        let percent = decode_percent(&userinfo);
        if percent.contains(':') {
            percent
        } else {
            decode_base64_text(&userinfo).ok_or("invalid ss userinfo")?
        }
    };
    let (method, password) = decoded_userinfo
        .split_once(':')
        .ok_or("invalid ss userinfo: expected method:password")?;
    if method.is_empty() || password.is_empty() {
        return Err("ss method or password is empty".to_string());
    }
    ensure_shadowsocks_method(method)?;
    let hostport = hostport
        .split_once('/')
        .map(|(host, _)| host.to_string())
        .unwrap_or(hostport);
    let (server, port) = parse_host_port(&hostport)?;
    if server.is_empty() {
        return Err("ss missing server".to_string());
    }
    let display_name = name.unwrap_or_else(|| format!("{server}:{port}"));
    let outbound = json!({
        "type": "shadowsocks",
        "server": server,
        "server_port": port,
        "method": method,
        "password": password
    });
    Ok(Node::new(
        display_name,
        source.to_string(),
        "shadowsocks".to_string(),
        server,
        port,
        outbound,
    ))
}
