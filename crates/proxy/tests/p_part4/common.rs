use crate::support::*;

/// Go `anthLineageBody`: minimal Anthropic-shaped body with each message as a user string message.
pub fn anth_lineage_body(msgs: &[&str]) -> Vec<u8> {
    let mut sb = String::from(r#"{"model":"m","messages":["#);
    for (i, m) in msgs.iter().enumerate() {
        if i > 0 {
            sb.push(',');
        }
        sb.push_str(&format!(r#"{{"role":"user","content":"{m}"}}"#));
    }
    sb.push_str("]}");
    sb.into_bytes()
}

/// Go `respLineageBody`: minimal Responses-shaped body (input array instead of messages).
pub fn resp_lineage_body(items: &[&str]) -> Vec<u8> {
    let mut sb = String::from(r#"{"model":"m","input":["#);
    for (i, it) in items.iter().enumerate() {
        if i > 0 {
            sb.push(',');
        }
        sb.push_str(&format!(r#"{{"type":"message","content":"{it}"}}"#));
    }
    sb.push_str("]}");
    sb.into_bytes()
}

/// Go `anthRawBody`: Anthropic-shaped body from raw message JSON literals.
pub fn anth_raw_body(msgs: &[&str]) -> Vec<u8> {
    format!(r#"{{"model":"m","messages":[{}]}}"#, msgs.join(",")).into_bytes()
}

/// Go `jsonutil.AsObj` + `jsonutil.ObjStr`: non-object / missing / non-string all yield `""`.
pub fn json_obj_str(obj: Option<&Value>, key: &str) -> String {
    obj.and_then(|o| o.get(key))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string()
}

/// Go `jsonutil.ToInt64`: integer/unsigned/float JSON numbers convert, everything else yields `0`.
pub fn json_to_int64(v: Option<&Value>) -> i64 {
    match v {
        Some(Value::Number(n)) => {
            if let Some(i) = n.as_i64() {
                i
            } else if let Some(u) = n.as_u64() {
                u as i64
            } else if let Some(f) = n.as_f64() {
                f as i64
            } else {
                0
            }
        }
        _ => 0,
    }
}

/// Go `config.ConfigPresence{"key": {}}`: a non-nil presence map naming literal JSON keys, so a false
/// bool field written in JSON still reads as explicitly present.
pub fn presence_keys(keys: &[&str]) -> ConfigPresence {
    ConfigPresence::Keys(keys.iter().map(|k| k.to_string()).collect())
}
