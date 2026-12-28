use super::*;

pub(super) fn add_auth(proxy: &Mapping, outbound: &mut Map<String, Value>) {
    if let Some(username) = yaml_scalar_str(proxy, "username") {
        outbound.insert("username".into(), json!(username));
    }
    if let Some(password) = yaml_scalar_str(proxy, "password") {
        outbound.insert("password".into(), json!(password));
    }
}

pub(super) fn yaml_scalar_str(map: &Mapping, key: &str) -> Option<String> {
    match map.get(key)? {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(flag) => Some(flag.to_string()),
        _ => None,
    }
}

pub(super) fn yaml_str<'a>(map: &'a Mapping, key: &str) -> Option<&'a str> {
    map.get(key).and_then(Value::as_str)
}

pub(super) fn yaml_u16(map: &Mapping, key: &str) -> Option<u16> {
    map.get(key)
        .and_then(Value::as_u64)
        .and_then(|value| u16::try_from(value).ok())
}

pub(super) fn yaml_u64(map: &Mapping, key: &str) -> Option<u64> {
    map.get(key).and_then(Value::as_u64)
}

pub(super) fn insert_duration(
    proxy: &Mapping,
    clash_key: &str,
    sing_key: &str,
    outbound: &mut Map<String, Value>,
) {
    let Some(value) = proxy.get(clash_key) else {
        return;
    };
    let duration = match value {
        Value::Number(number) => number
            .as_u64()
            .filter(|seconds| *seconds > 0)
            .map(|seconds| format!("{seconds}s")),
        Value::String(text) => {
            let text = text.trim();
            is_go_duration(text).then(|| text.to_string())
        }
        _ => None,
    };
    if let Some(duration) = duration {
        outbound.insert(sing_key.to_string(), json!(duration));
    }
}

pub(super) fn yaml_bool(map: &Mapping, key: &str) -> Option<bool> {
    map.get(key).and_then(Value::as_bool)
}
