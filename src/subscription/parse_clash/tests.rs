use super::*;

#[test]
fn parses_common_clash_proxies() {
    let yaml = r#"
proxies:
  - name: "香港 SS"
    type: ss
    server: example.com
    port: 443
    cipher: aes-128-gcm
    password: secret
  - name: "日本 VMess"
    type: vmess
    server: 2001:db8::1
    port: 443
    uuid: 11111111-1111-1111-1111-111111111111
    alterId: 0
    cipher: auto
    tls: true
    network: ws
    servername: cdn.example.com
    ws-opts:
      path: /ws
      headers:
        Host: cdn.example.com
  - name: "美国 Trojan"
    type: trojan
    server: example.net
    port: 443
    password: pass
    sni: example.net
"#;
    let (nodes, unsupported) = parse_clash(yaml, "test").unwrap();
    assert_eq!(unsupported.len(), 0);
    assert_eq!(nodes.len(), 3);
    assert_eq!(nodes[0].protocol, "shadowsocks");
    assert_eq!(nodes[1].server, "2001:db8::1");
    assert_eq!(nodes[1].outbound.value()["transport"]["type"], "ws");
    assert_eq!(
        nodes[1].outbound.value()["tls"]["server_name"],
        "cdn.example.com"
    );
    assert_eq!(nodes[2].outbound.value()["type"], "trojan");
}

#[test]
fn skips_unsupported_protocol_enums() {
    let yaml = r#"
proxies:
  - name: legacy-cipher
    type: ss
    server: example.com
    port: 443
    cipher: rc4-md5
    password: secret
  - name: bad-vmess-security
    type: vmess
    server: example.com
    port: 443
    uuid: 11111111-1111-1111-1111-111111111111
    cipher: rc4
  - name: bad-vless-flow
    type: vless
    server: example.com
    port: 443
    uuid: 11111111-1111-1111-1111-111111111111
    flow: xtls-rprx-origin
  - name: bad-hy2-obfs
    type: hysteria2
    server: example.com
    port: 443
    password: secret
    obfs: unknown
"#;
    let (nodes, unsupported) = parse_clash(yaml, "test").unwrap();
    assert!(nodes.is_empty());
    assert_eq!(unsupported.len(), 4);
    assert!(unsupported
        .iter()
        .any(|(_, reason)| reason.contains("cipher")));
    assert!(unsupported
        .iter()
        .any(|(_, reason)| reason.contains("vmess security")));
    assert!(unsupported
        .iter()
        .any(|(_, reason)| reason.contains("vless flow")));
    assert!(unsupported
        .iter()
        .any(|(_, reason)| reason.contains("hysteria2 obfs")));
}

#[test]
fn skips_shadowsocks_plugin() {
    let yaml = r#"
proxies:
  - name: plugin
    type: ss
    server: example.com
    port: 443
    cipher: aes-128-gcm
    password: secret
    plugin: obfs
"#;
    let (nodes, unsupported) = parse_clash(yaml, "test").unwrap();
    assert!(nodes.is_empty());
    assert_eq!(unsupported.len(), 1);
}

#[test]
fn rejects_zero_ports_and_empty_credentials() {
    let yaml = r#"
proxies:
  - name: zero
    type: ss
    server: example.com
    port: 0
    cipher: aes-128-gcm
    password: secret
  - name: empty-password
    type: ss
    server: example.com
    port: 443
    cipher: aes-128-gcm
    password: ""
"#;
    let (nodes, unsupported) = parse_clash(yaml, "test").unwrap();
    assert!(nodes.is_empty());
    assert_eq!(unsupported.len(), 2);
    assert!(unsupported
        .iter()
        .any(|(_, reason)| reason.contains("port")));
    assert!(unsupported
        .iter()
        .any(|(_, reason)| reason.contains("empty")));
}

#[test]
fn reports_unsupported_type() {
    let yaml = r#"
proxies:
  - name: wg
    type: wireguard
    server: example.com
    port: 51820
"#;
    let (nodes, unsupported) = parse_clash(yaml, "test").unwrap();
    assert!(nodes.is_empty());
    assert!(unsupported[0].1.contains("wireguard"));
}

#[test]
fn parses_anytls_with_tls_and_session_tuning() {
    let yaml = r#"
proxies:
  - name: "anytls node"
    type: anytls
    server: example.com
    port: 8443
    password: secret
    sni: cdn.example.com
    alpn: [h2, http/1.1]
    skip-cert-verify: true
    client-fingerprint: chrome
    idle-session-check-interval: 30
    idle-session-timeout: 1m
    min-idle-session: 2
"#;
    let (nodes, unsupported) = parse_clash(yaml, "test").unwrap();
    assert!(unsupported.is_empty());
    assert_eq!(nodes.len(), 1);
    let outbound = nodes[0].outbound.value();
    assert_eq!(nodes[0].protocol, "anytls");
    assert_eq!(outbound["type"], "anytls");
    assert_eq!(outbound["server_port"], 8443);
    assert_eq!(outbound["password"], "secret");
    assert_eq!(outbound["tls"]["enabled"], true);
    assert_eq!(outbound["tls"]["server_name"], "cdn.example.com");
    assert_eq!(outbound["tls"]["insecure"], true);
    assert_eq!(outbound["tls"]["utls"]["fingerprint"], "chrome");
    assert_eq!(outbound["idle_session_check_interval"], "30s");
    assert_eq!(outbound["idle_session_timeout"], "1m");
    assert_eq!(outbound["min_idle_session"], 2);
}

#[test]
fn anytls_drops_invalid_duration_and_requires_password() {
    let yaml = r#"
proxies:
  - name: "bad duration"
    type: anytls
    server: example.com
    port: 443
    password: secret
    idle-session-timeout: soon
  - name: "no password"
    type: anytls
    server: example.com
    port: 443
  - name: "empty password"
    type: anytls
    server: example.com
    port: 443
    password: ""
  - name: "camouflage"
    type: anytls
    server: example.com
    port: 443
    password: secret
    shadow-tls-opts:
      version: 3
      password: pass
"#;
    let (nodes, unsupported) = parse_clash(yaml, "test").unwrap();
    assert_eq!(nodes.len(), 1);
    assert_eq!(nodes[0].outbound.value()["tls"]["enabled"], true);
    assert!(nodes[0]
        .outbound
        .value()
        .get("idle_session_timeout")
        .is_none());
    assert_eq!(unsupported.len(), 3);
    assert!(unsupported[0].1.contains("missing password"));
    assert!(unsupported[1].1.contains("missing password"));
    assert!(unsupported[2].1.contains("camouflage"));
}

#[test]
fn go_duration_validation() {
    for valid in [
        "30s", "1m", "1h30m", "500ms", "1.5s", ".5s", "250us", "100ns",
    ] {
        assert!(
            crate::config::is_go_duration(valid),
            "{valid} should be valid"
        );
    }
    for invalid in ["", "soon", "30", "s", "1d", "-5s", "1x", "1m3", "1.s"] {
        assert!(
            !crate::config::is_go_duration(invalid),
            "{invalid} should be invalid"
        );
    }
}

#[test]
fn parses_yaml_1_1_boolean_words() {
    let yaml = r#"
proxies:
  - name: booleans
    type: http
    server: example.com
    port: 443
    tls: yes
    skip-cert-verify: yes
"#;
    let (nodes, unsupported) = parse_clash(yaml, "test").unwrap();
    assert!(unsupported.is_empty());
    assert_eq!(nodes[0].outbound.value()["tls"]["enabled"], true);
    assert_eq!(nodes[0].outbound.value()["tls"]["insecure"], true);
}

#[test]
fn maps_http_tls_and_rejects_unknown_transport() {
    let yaml = r#"
proxies:
  - name: secure http
    type: http
    server: example.com
    port: 443
    tls: true
    skip-cert-verify: true
    servername: proxy.example.com
  - name: bad transport
    type: vless
    server: example.com
    port: 443
    uuid: 11111111-1111-1111-1111-111111111111
    network: kcp
"#;
    let (nodes, unsupported) = parse_clash(yaml, "test").unwrap();
    assert_eq!(nodes.len(), 1);
    assert_eq!(nodes[0].outbound.value()["tls"]["enabled"], true);
    assert_eq!(nodes[0].outbound.value()["tls"]["insecure"], true);
    assert_eq!(
        nodes[0].outbound.value()["tls"]["server_name"],
        "proxy.example.com"
    );
    assert_eq!(unsupported.len(), 1);
    assert!(unsupported[0].1.contains("unsupported transport"));
}

#[test]
fn clash_rejects_too_many_nodes() {
    let mut yaml = String::from("proxies:\n");
    for index in 1..=super::super::MAX_NODES_PER_SOURCE + 1 {
        yaml.push_str(&format!(
                "  - name: n{index}\n    type: ss\n    server: example.com\n    port: {index}\n    cipher: aes-128-gcm\n    password: p\n"
            ));
    }
    let err = parse_clash(&yaml, "test").unwrap_err();
    assert!(err.contains("more than"), "{err}");
}

#[test]
fn clash_rejects_http_obfs_but_keeps_h2() {
    let yaml = r#"
proxies:
  - name: http obfs
    type: vmess
    server: example.com
    port: 443
    uuid: 11111111-1111-1111-1111-111111111111
    network: http
    http-opts:
      path: /obfs
  - name: h2
    type: vmess
    server: example.com
    port: 443
    uuid: 11111111-1111-1111-1111-111111111111
    network: h2
    h2-opts:
      host: cdn.example.com
      path: /h2
"#;
    let (nodes, unsupported) = parse_clash(yaml, "test").unwrap();
    assert_eq!(nodes.len(), 1);
    assert_eq!(nodes[0].outbound.value()["transport"]["type"], "http");
    assert_eq!(unsupported.len(), 1);
    assert!(
        unsupported[0].1.contains("Clash HTTP obfs"),
        "{}",
        unsupported[0].1
    );
}

#[test]
fn clash_normalizes_uppercase_network() {
    let yaml = r#"
proxies:
  - name: upper ws
    type: vmess
    server: example.com
    port: 443
    uuid: 11111111-1111-1111-1111-111111111111
    network: WS
    ws-opts:
      path: /ws
"#;
    let (nodes, unsupported) = parse_clash(yaml, "test").unwrap();
    assert_eq!(unsupported.len(), 0);
    assert_eq!(nodes[0].outbound.value()["transport"]["type"], "ws");
}

#[test]
fn clash_rejects_reality_without_public_key() {
    let yaml = r#"
proxies:
  - name: missing key
    type: vless
    server: example.com
    port: 443
    uuid: 11111111-1111-1111-1111-111111111111
    tls: true
    reality-opts:
      short-id: "1234"
  - name: with key
    type: vless
    server: example.com
    port: 443
    uuid: 11111111-1111-1111-1111-111111111111
    tls: true
    servername: example.com
    reality-opts:
      public-key: MDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWY
      short-id: "1234"
"#;
    let (nodes, unsupported) = parse_clash(yaml, "test").unwrap();
    assert_eq!(nodes.len(), 1);
    assert_eq!(
        nodes[0].outbound.value()["tls"]["reality"]["public_key"],
        "MDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWY"
    );
    assert_eq!(unsupported.len(), 1);
    assert!(
        unsupported[0].1.contains("public-key"),
        "{}",
        unsupported[0].1
    );
}

#[test]
fn clash_reality_defaults_fingerprint_to_chrome() {
    let yaml = r#"
proxies:
  - name: no fp
    type: vless
    server: example.com
    port: 443
    uuid: 11111111-1111-1111-1111-111111111111
    tls: true
    reality-opts:
      public-key: MDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWY
  - name: legacy fp
    type: vless
    server: example.com
    port: 443
    uuid: 11111111-1111-1111-1111-111111111111
    tls: true
    client-fingerprint: chrome_pq
    reality-opts:
      public-key: MDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWY
"#;
    let (nodes, unsupported) = parse_clash(yaml, "test").unwrap();
    assert_eq!(unsupported.len(), 0);
    assert_eq!(nodes.len(), 2);
    for node in &nodes {
        assert_eq!(
            node.outbound.value()["tls"]["utls"]["fingerprint"],
            "chrome"
        );
    }
}

#[test]
fn clash_rejects_invalid_reality_key_and_uuid() {
    let yaml = r#"
proxies:
  - name: bad key
    type: vless
    server: example.com
    port: 443
    uuid: 11111111-1111-1111-1111-111111111111
    tls: true
    reality-opts:
      public-key: abc
  - name: bad uuid
    type: vmess
    server: example.com
    port: 443
    uuid: uuid
    cipher: auto
"#;
    let (nodes, unsupported) = parse_clash(yaml, "test").unwrap();
    assert!(nodes.is_empty());
    assert_eq!(unsupported.len(), 2);
    assert!(unsupported[0].1.contains("public key"));
    assert!(unsupported[1].1.contains("uuid"));
}

#[test]
fn clash_hysteria2_maps_ports_and_hop_interval() {
    let yaml = r#"
proxies:
  - name: hopping
    type: hysteria2
    server: example.com
    port: 443
    password: secret
    ports: "443,8443-9000"
    hop-interval: 15
"#;
    let (nodes, unsupported) = parse_clash(yaml, "test").unwrap();
    assert_eq!(unsupported.len(), 0);
    let outbound = nodes[0].outbound.value();
    assert_eq!(outbound["server_ports"][0], "443:443");
    assert_eq!(outbound["server_ports"][1], "8443:9000");
    assert_eq!(outbound["hop_interval"], "15s");
}

#[test]
fn clash_hysteria2_obfs_requires_a_password() {
    let yaml = r#"
proxies:
  - name: h
    type: hysteria2
    server: example.com
    port: 443
    password: secret
    obfs: salamander
"#;
    let (nodes, unsupported) = parse_clash(yaml, "test").unwrap();
    assert!(nodes.is_empty());
    assert_eq!(unsupported.len(), 1);
    assert!(
        unsupported[0].1.contains("obfs-password"),
        "{:?}",
        unsupported
    );
}

#[test]
fn clash_socks5_with_tls_is_rejected() {
    let yaml = r#"
proxies:
  - name: s
    type: socks5
    server: example.com
    port: 1080
    tls: true
    username: user
    password: pass
"#;
    let (nodes, unsupported) = parse_clash(yaml, "test").unwrap();
    assert!(nodes.is_empty());
    assert_eq!(unsupported.len(), 1);
    assert!(unsupported[0].1.contains("TLS"), "{:?}", unsupported);
}

#[test]
fn clash_numeric_credentials_are_preserved() {
    let yaml = r#"
proxies:
  - name: s
    type: socks5
    server: example.com
    port: 1080
    username: 42
    password: 123456
  - name: ss
    type: ss
    server: example.com
    port: 443
    cipher: aes-128-gcm
    password: 123456
"#;
    let (nodes, unsupported) = parse_clash(yaml, "test").unwrap();
    assert!(unsupported.is_empty(), "{unsupported:?}");
    assert_eq!(nodes.len(), 2);
    assert_eq!(nodes[0].outbound.value()["username"], "42");
    assert_eq!(nodes[0].outbound.value()["password"], "123456");
    assert_eq!(nodes[1].outbound.value()["password"], "123456");
}

#[test]
fn clash_transports_fill_defaults_like_uri_parsing() {
    let yaml = r#"
proxies:
  - name: ws
    type: vmess
    server: example.com
    port: 443
    uuid: 11111111-1111-1111-1111-111111111111
    cipher: auto
    network: ws
  - name: h2
    type: vless
    server: example.com
    port: 443
    uuid: 11111111-1111-1111-1111-111111111111
    network: h2
    tls: true
    h2-opts:
      host: cdn.example.com
"#;
    let (nodes, unsupported) = parse_clash(yaml, "test").unwrap();
    assert!(unsupported.is_empty(), "{unsupported:?}");
    assert_eq!(nodes[0].outbound.value()["transport"]["path"], "/");
    assert_eq!(
        nodes[1].outbound.value()["transport"]["host"],
        json!(["cdn.example.com"])
    );
    assert_eq!(nodes[1].outbound.value()["transport"]["path"], "/");
}
