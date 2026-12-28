use super::*;

#[test]
fn parses_ss_sip002() {
    let uri = "ss://YWVzLTEyOC1nY206c2VjcmV0@example.com:443#%E9%A6%99%E6%B8%AF";
    let node = parse_uri(uri, "test").unwrap();
    assert_eq!(node.protocol, "shadowsocks");
    assert_eq!(node.server, "example.com");
    assert_eq!(node.port, 443);
    assert_eq!(node.name, "香港");
    assert_eq!(node.outbound.value()["method"], "aes-128-gcm");
}

#[test]
fn decodes_credentials_and_names() {
    let node = parse_uri("trojan://p%40ss@example.com:443#%E6%97%A5%E6%9C%AC", "test").unwrap();
    assert_eq!(node.outbound.value()["password"], "p@ss");
    assert_eq!(node.name, "日本");

    let proxy = parse_uri("https://us%40er:p%20w@example.com#https", "test").unwrap();
    assert_eq!(proxy.outbound.value()["username"], "us@er");
    assert_eq!(proxy.outbound.value()["password"], "p w");
    assert_eq!(proxy.outbound.value()["server_port"], 443);
    assert_eq!(proxy.outbound.value()["tls"]["enabled"], true);
    assert_eq!(proxy.name, "https");
}

#[test]
fn treats_none_security_and_transport_errors_explicitly() {
    let plain = "vless://11111111-1111-1111-1111-111111111111@example.com:443?security=none#v";
    let node = parse_uri(plain, "test").unwrap();
    assert!(node.outbound.value().get("tls").is_none());

    let tls = "vless://11111111-1111-1111-1111-111111111111@example.com:443?security=tls&sni=example.com#v";
    assert_eq!(
        parse_uri(tls, "test").unwrap().outbound.value()["tls"]["enabled"],
        true
    );

    let err = parse_uri(
        "vless://11111111-1111-1111-1111-111111111111@example.com:443?type=kcp#v",
        "test",
    )
    .unwrap_err();
    assert!(err.contains("unsupported transport"), "{err}");
}

#[test]
fn vmess_tls_none_stays_plain() {
    let payload = serde_json::json!({
        "v": "2", "ps": "vmess", "add": "example.com", "port": "443",
        "id": "11111111-1111-1111-1111-111111111111", "aid": "0",
        "net": "tcp", "tls": "none"
    });
    let encoded = STANDARD.encode(payload.to_string());
    let node = parse_uri(&format!("vmess://{encoded}"), "test").unwrap();
    assert!(node.outbound.value().get("tls").is_none());
}

#[test]
fn parses_vmess_json() {
    let payload = serde_json::json!({
        "v": "2", "ps": "vmess", "add": "example.com", "port": "443",
        "id": "11111111-1111-1111-1111-111111111111", "aid": "0",
        "net": "ws", "host": "cdn.example.com", "path": "/ws", "tls": "tls",
        "sni": "cdn.example.com"
    });
    let encoded = STANDARD.encode(payload.to_string());
    let node = parse_uri(&format!("vmess://{encoded}"), "test").unwrap();
    assert_eq!(node.protocol, "vmess");
    assert_eq!(node.outbound.value()["transport"]["type"], "ws");
    assert_eq!(
        node.outbound.value()["tls"]["server_name"],
        "cdn.example.com"
    );
}

#[test]
fn parses_vless_reality() {
    let uri = "vless://11111111-1111-1111-1111-111111111111@example.com:443?type=tcp&security=reality&sni=example.com&pbk=MDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWY&sid=1234&fp=chrome#vless";
    let node = parse_uri(uri, "test").unwrap();
    assert_eq!(node.protocol, "vless");
    assert_eq!(
        node.outbound.value()["tls"]["reality"]["public_key"],
        "MDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWY"
    );
    assert_eq!(
        node.outbound.value()["tls"]["utls"]["fingerprint"],
        "chrome"
    );
}

#[test]
fn reality_requires_usable_fingerprint() {
    let base = "vless://11111111-1111-1111-1111-111111111111@example.com:443?security=reality&pbk=MDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWY";
    let missing = parse_uri(base, "test").unwrap();
    assert_eq!(
        missing.outbound.value()["tls"]["utls"]["fingerprint"],
        "chrome"
    );
    let legacy = parse_uri(&format!("{base}&fp=chrome_pq"), "test").unwrap();
    assert_eq!(
        legacy.outbound.value()["tls"]["utls"]["fingerprint"],
        "chrome"
    );
    let err = parse_uri(&format!("{base}&fp=bogus"), "test").unwrap_err();
    assert!(err.contains("fingerprint"), "{err}");
}

#[test]
fn vless_reality_rejects_empty_or_invalid_keys() {
    let base = "vless://11111111-1111-1111-1111-111111111111@example.com:443?security=reality";
    assert!(parse_uri(&format!("{base}&pbk="), "test")
        .unwrap_err()
        .contains("public key"));
    assert!(parse_uri(&format!("{base}&pbk=abc"), "test")
        .unwrap_err()
        .contains("public key"));
    let valid = format!("{base}&pbk=MDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWY");
    assert!(parse_uri(&format!("{valid}&sid=zz"), "test")
        .unwrap_err()
        .contains("short id"));
    assert!(parse_uri(&format!("{valid}&sid=123"), "test")
        .unwrap_err()
        .contains("short id"));
    assert!(parse_uri(&valid, "test").is_ok());
}

#[test]
fn rejects_invalid_uuid_in_all_uuid_protocols() {
    assert!(
        parse_uri("vless://not-a-uuid@example.com:443?security=tls#v", "test")
            .unwrap_err()
            .contains("uuid")
    );
    assert!(
        parse_uri("tuic://not-a-uuid:pass@example.com:443#t", "test")
            .unwrap_err()
            .contains("uuid")
    );
    let vmess = format!(
        "vmess://{}",
        STANDARD.encode(r#"{"add":"example.com","port":"443","id":"uuid","net":"tcp"}"#)
    );
    assert!(parse_uri(&vmess, "test").unwrap_err().contains("uuid"));
}

#[test]
fn vmess_maps_fp_alpn_and_allow_insecure() {
    let vmess = format!(
            "vmess://{}",
            STANDARD.encode(
                r#"{"add":"example.com","port":"443","id":"11111111-1111-1111-1111-111111111111","net":"ws","tls":"tls","sni":"example.com","fp":"firefox","alpn":"h2,http/1.1","allowInsecure":true}"#
            )
        );
    let node = parse_uri(&vmess, "test").unwrap();
    let tls = &node.outbound.value()["tls"];
    assert_eq!(tls["utls"]["fingerprint"], "firefox");
    assert_eq!(tls["alpn"][0], "h2");
    assert_eq!(tls["alpn"][1], "http/1.1");
    assert_eq!(tls["insecure"], true);
}

#[test]
fn hysteria2_maps_port_hopping() {
    let mport = parse_uri(
        "hysteria2://pass@example.com:443?mport=443,8443-9000#h",
        "test",
    )
    .unwrap();
    assert_eq!(mport.outbound.value()["server_port"], 443);
    assert_eq!(mport.outbound.value()["server_ports"][0], "443:443");
    assert_eq!(mport.outbound.value()["server_ports"][1], "8443:9000");

    let authority = parse_uri("hysteria2://pass@example.com:443,8443-9000#h", "test").unwrap();
    assert_eq!(authority.outbound.value()["server_port"], 443);
    assert_eq!(authority.outbound.value()["server_ports"][1], "8443:9000");

    let ipv6 = parse_uri("hysteria2://pass@[::1]:443,8443#h", "test").unwrap();
    assert_eq!(ipv6.server, "::1");
    assert_eq!(ipv6.outbound.value()["server_ports"][1], "8443:8443");

    assert!(parse_uri("hysteria2://pass@example.com:443?mport=0#h", "test").is_err());
    assert!(parse_uri("hysteria2://pass@example.com:443?mport=9000-8000#h", "test").is_err());
    assert!(parse_uri("hysteria2://pass@example.com:abc,def#h", "test").is_err());
}

#[test]
fn hysteria2_accepts_gecko_obfs() {
    let node = parse_uri(
        "hysteria2://pass@example.com:443?obfs=gecko&obfs-password=x#h",
        "test",
    )
    .unwrap();
    assert_eq!(node.outbound.value()["obfs"]["type"], "gecko");
}

#[test]
fn accepts_uppercase_scheme_and_keeps_colons_in_single_secret_schemes() {
    let ss = "SS://YWVzLTEyOC1nY206c2VjcmV0@example.com:443#a";
    assert_eq!(parse_uri(ss, "test").unwrap().protocol, "shadowsocks");

    let trojan = parse_uri("trojan://p:ss@example.com:443#t", "test").unwrap();
    assert_eq!(trojan.outbound.value()["password"], "p:ss");

    let hy2 = parse_uri("hysteria2://p:ss@example.com:443#h", "test").unwrap();
    assert_eq!(hy2.outbound.value()["password"], "p:ss");
}

#[test]
fn vmess_normalizes_bracketed_ipv6_and_rejects_zero_ports() {
    let payload = serde_json::json!({
        "v": "2", "ps": "vmess", "add": "[2001:db8::1]", "port": "443",
        "id": "11111111-1111-1111-1111-111111111111", "aid": "0", "net": "tcp"
    });
    let encoded = STANDARD.encode(payload.to_string());
    let node = parse_uri(&format!("vmess://{encoded}"), "test").unwrap();
    assert_eq!(node.server, "2001:db8::1");
    assert_eq!(node.outbound.value()["server"], "2001:db8::1");

    let zero = serde_json::json!({
        "v": "2", "ps": "vmess", "add": "example.com", "port": "0",
        "id": "11111111-1111-1111-1111-111111111111"
    });
    let encoded = STANDARD.encode(zero.to_string());
    assert!(parse_uri(&format!("vmess://{encoded}"), "test").is_err());
}

#[test]
fn rejects_zero_port_and_empty_ss_credentials() {
    assert!(parse_uri("trojan://pass@example.com:0#t", "test").is_err());
    assert!(parse_uri("ss://YWVzLTEyOC1nY206@example.com:443#a", "test").is_err());
}

#[test]
fn parses_trojan_and_hysteria2() {
    let trojan = parse_uri("trojan://pass@example.com:443?sni=example.com#t", "test").unwrap();
    assert_eq!(trojan.outbound.value()["type"], "trojan");
    let hy2 = parse_uri(
        "hysteria2://pass@example.com:443?sni=example.com&obfs=salamander&obfs-password=secret#h",
        "test",
    )
    .unwrap();
    assert_eq!(hy2.outbound.value()["obfs"]["type"], "salamander");
}

#[test]
fn rejects_unsupported_scheme() {
    assert!(parse_uri("wireguard://abc", "test").is_err());
}

#[test]
fn unsupported_names_do_not_expose_userinfo() {
    let (_, unsupported) =
        parse_uri_list("trojan://user:secret@example.com:443?type=quic#bad", "test").unwrap();
    assert_eq!(unsupported.len(), 1);
    assert_eq!(unsupported[0].0, "trojan://example.com");
    assert!(!unsupported[0].0.contains("secret"));
}

#[test]
fn unsupported_base64_names_do_not_expose_credentials() {
    let (_, unsupported) = parse_uri_list(
        "vmess://eyJpZCI6InNlY3JldC11dWlkIn0=\nss://YWVzLTEyOC1nY206c2VjcmV0@example.com:0#bad",
        "test",
    )
    .unwrap();
    assert_eq!(unsupported.len(), 2);
    assert_eq!(unsupported[0].0, "vmess://…");
    assert!(!unsupported[0].0.contains("secret"));
    assert!(!unsupported[1].0.contains("secret"));
}

#[test]
fn rejects_unsupported_protocol_enums() {
    assert!(parse_uri("ss://rc4-md5:secret@example.com:443#a", "test").is_err());
    let vmess = format!(
            "vmess://{}",
            STANDARD.encode(
                r#"{"add":"example.com","port":"443","id":"11111111-1111-1111-1111-111111111111","net":"tcp","scy":"rc4"}"#
            )
        );
    assert!(parse_uri(&vmess, "test").is_err());
    assert!(parse_uri(
        "vless://11111111-1111-1111-1111-111111111111@example.com:443?flow=xtls-rprx-origin#v",
        "test"
    )
    .is_err());
    assert!(parse_uri("hysteria2://pass@example.com:443?obfs=unknown#h", "test").is_err());
}

#[test]
fn uri_list_skips_comments_and_reports_bad_lines() {
    let text = "# comment\nss://YWVzLTEyOC1nY206c2VjcmV0@example.com:443#a\nwireguard://x\n";
    let (nodes, unsupported) = parse_uri_list(text, "test").unwrap();
    assert_eq!(nodes.len(), 1);
    assert_eq!(unsupported.len(), 1);
}

#[test]
fn uri_list_rejects_too_many_nodes() {
    let text: String = (1..=super::super::MAX_NODES_PER_SOURCE + 1)
        .map(|port| format!("ss://YWVzLTEyOC1nY206c2VjcmV0@example.com:{port}#n{port}\n"))
        .collect();
    let err = parse_uri_list(&text, "test").unwrap_err();
    assert!(err.contains("more than"), "{err}");
}

#[test]
fn uri_list_rejects_too_many_unsupported_entries() {
    let text = "wireguard://x\n".repeat(super::super::MAX_UNSUPPORTED_PER_SOURCE + 1);
    let err = parse_uri_list(&text, "test").unwrap_err();
    assert!(err.contains("unsupported entries"), "{err}");
}

#[test]
fn http_keeps_explicit_port_and_defaults_to_80() {
    assert_eq!(
        parse_uri("http://example.com:80#a", "test")
            .unwrap()
            .outbound
            .value()["server_port"],
        80
    );
    assert_eq!(
        parse_uri("http://example.com#a", "test")
            .unwrap()
            .outbound
            .value()["server_port"],
        80
    );
    assert_eq!(
        parse_uri("http://example.com:8080#a", "test")
            .unwrap()
            .outbound
            .value()["server_port"],
        8080
    );
    assert_eq!(
        parse_uri("https://example.com:443#a", "test")
            .unwrap()
            .outbound
            .value()["server_port"],
        443
    );
    assert_eq!(
        parse_uri("https://example.com#a", "test")
            .unwrap()
            .outbound
            .value()["server_port"],
        443
    );
}

#[test]
fn uppercase_transport_is_normalized() {
    let vless = parse_uri(
        "vless://11111111-1111-1111-1111-111111111111@example.com:443?type=WS&security=tls#v",
        "test",
    )
    .unwrap();
    assert_eq!(vless.outbound.value()["transport"]["type"], "ws");

    let trojan = parse_uri(
        "trojan://pass@example.com:443?type=GRPC&serviceName=svc#t",
        "test",
    )
    .unwrap();
    assert_eq!(trojan.outbound.value()["transport"]["type"], "grpc");

    let payload = serde_json::json!({
        "add": "example.com", "port": "443",
        "id": "11111111-1111-1111-1111-111111111111",
        "net": "WS", "host": "cdn.example.com", "path": "/ws"
    });
    let vmess = parse_uri(
        &format!("vmess://{}", STANDARD.encode(payload.to_string())),
        "test",
    )
    .unwrap();
    assert_eq!(vmess.outbound.value()["transport"]["type"], "ws");
}

#[test]
fn rejects_tcp_header_obfs() {
    let payload = serde_json::json!({
        "add": "example.com", "port": "443",
        "id": "11111111-1111-1111-1111-111111111111",
        "net": "tcp", "type": "http"
    });
    let err = parse_uri(
        &format!("vmess://{}", STANDARD.encode(payload.to_string())),
        "test",
    )
    .unwrap_err();
    assert!(err.contains("header obfs"), "{err}");

    let err = parse_uri(
        "vless://11111111-1111-1111-1111-111111111111@example.com:443?type=tcp&headerType=http#v",
        "test",
    )
    .unwrap_err();
    assert!(err.contains("header obfs"), "{err}");

    assert!(parse_uri(
        "vless://11111111-1111-1111-1111-111111111111@example.com:443?type=tcp&headerType=none#v",
        "test"
    )
    .is_ok());
}

#[test]
fn ss_accepts_trailing_slash_and_empty_fragment() {
    let node = parse_uri("ss://YWVzLTEyOC1nY206c2VjcmV0@example.com:443/", "test").unwrap();
    assert_eq!(node.port, 443);
    assert_eq!(node.name, "example.com:443");

    let node = parse_uri("ss://YWVzLTEyOC1nY206c2VjcmV0@example.com:443#", "test").unwrap();
    assert_eq!(node.name, "example.com:443");
}

#[test]
fn ws_links_ignore_stale_tcp_header_fields() {
    let payload = serde_json::json!({
        "add": "example.com", "port": "443",
        "id": "11111111-1111-1111-1111-111111111111",
        "net": "ws", "type": "http", "path": "/ws"
    });
    let node = parse_uri(
        &format!("vmess://{}", STANDARD.encode(payload.to_string())),
        "test",
    )
    .unwrap();
    assert_eq!(node.protocol, "vmess");

    let node = parse_uri(
            "vless://11111111-1111-1111-1111-111111111111@example.com:443?type=ws&headerType=http&path=%2Fws#v",
            "test",
        )
        .unwrap();
    assert_eq!(node.protocol, "vless");
}

#[test]
fn hysteria2_obfs_requires_a_password() {
    let err = parse_uri(
        "hysteria2://secret@example.com:443?obfs=salamander#h",
        "test",
    )
    .unwrap_err();
    assert!(err.contains("obfs-password"), "{err}");

    let node = parse_uri(
        "hysteria2://secret@example.com:443?obfs=salamander&obfs-password=xyz#h",
        "test",
    )
    .unwrap();
    assert_eq!(node.outbound.value()["obfs"]["password"], "xyz");
}

#[test]
fn socks_uri_with_tls_is_rejected() {
    let err = parse_uri("socks5://user:pass@example.com:1080?tls=true#s", "test").unwrap_err();
    assert!(err.contains("TLS"), "{err}");
}

#[test]
fn query_values_keep_plus_characters() {
    let node = parse_uri(
        "trojan://secret@example.com:443?type=ws&path=%2Fws%2Ba&sni=example.com#t",
        "test",
    )
    .unwrap();
    assert_eq!(node.outbound.value()["transport"]["path"], "/ws+a");
}

#[test]
fn unbracketed_ipv6_hosts_are_rejected() {
    for uri in [
        "ss://YWVzLTEyOC1nY206c2VjcmV0@2001:db8::1",
        "ss://YWVzLTEyOC1nY206c2VjcmV0@::1",
    ] {
        let err = parse_uri(uri, "test").unwrap_err();
        assert!(err.contains("IPv6"), "{err}");
    }
    let node = parse_uri("ss://YWVzLTEyOC1nY206c2VjcmV0@[2001:db8::1]:443#v6", "test").unwrap();
    assert_eq!(node.server, "2001:db8::1");
}

#[test]
fn trojan_and_hysteria2_keep_utls_fingerprint() {
    let trojan = parse_uri(
        "trojan://secret@example.com:443?sni=example.com&fp=chrome#t",
        "test",
    )
    .unwrap();
    assert_eq!(
        trojan.outbound.value()["tls"]["utls"]["fingerprint"],
        "chrome"
    );
    let hysteria2 = parse_uri(
        "hysteria2://secret@example.com:443?sni=example.com&fp=firefox#h",
        "test",
    )
    .unwrap();
    assert_eq!(
        hysteria2.outbound.value()["tls"]["utls"]["fingerprint"],
        "firefox"
    );
}
