// Compact JSON line rendering and the deterministic read-token estimate.
//
// The renderer must match src/uni_edit/cli.py render_compact_json_line:
// ensure_ascii=false, separators (",", ":"), one trailing LF, canonical
// UTF-8 bytes. serde_json with preserve_order matches insertion order.

use serde_json::Value;

pub fn compact_json_line(value: &Value) -> Vec<u8> {
    let mut rendered = serde_json::to_vec(value).expect("serialize compact json");
    rendered.push(b'\n');
    rendered
}

pub fn compact_json_line_metrics(value: &Value) -> (usize, usize) {
    let rendered = compact_json_line(value);
    let text = String::from_utf8(rendered.clone()).expect("compact json is utf-8");
    let char_count = text.chars().count();
    (
        rendered.len(),
        estimate_read_tokens_from_counts(rendered.len(), char_count),
    )
}

// ADR-0035 deterministic blend: max(1, ceil((3*bytes - chars) / 8)), 0 for
// empty. Mirrors core.estimate_read_tokens_from_counts exactly.
pub fn estimate_read_tokens_from_counts(byte_count: usize, char_count: usize) -> usize {
    if byte_count == 0 {
        return 0;
    }
    let numerator = 3 * (byte_count as i64) - (char_count as i64) + 7;
    let value = numerator.div_euclid(8);
    value.max(1) as usize
}

pub fn canonical_json_bytes(value: &Value) -> Vec<u8> {
    // Sorted keys, compact separators; used inside continuation payloads.
    let sorted = sort_value(value);
    serde_json::to_vec(&sorted).expect("serialize canonical json")
}

fn sort_value(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut sorted = serde_json::Map::new();
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            for key in keys {
                sorted.insert(key.clone(), sort_value(&map[key]));
            }
            Value::Object(sorted)
        }
        Value::Array(items) => Value::Array(items.iter().map(sort_value).collect()),
        other => other.clone(),
    }
}
