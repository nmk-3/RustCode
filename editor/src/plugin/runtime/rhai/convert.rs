//! Rhai の値と JSON の変換。
use rhai::{Array, Dynamic, FnPtr, INT, Map};
use serde_json::{Number, Value};

/// 呼び出しをまたいで持つ値や、アプリに渡す値の入れ子の深さ。
pub(super) const MAX_VALUE_DEPTH: usize = 32;

/// `budget` は残りのバイト数。深すぎる入れ子は、後で複製や破棄をするときにスタックがあふれる。
pub(super) fn to_json(value: &Dynamic, depth: usize, budget: &mut usize) -> Result<Value, String> {
    if depth > MAX_VALUE_DEPTH {
        return Err(crate::tr!("Saved values can be nested up to {max} levels", max = MAX_VALUE_DEPTH));
    }
    if value.is::<FnPtr>() {
        return Err(crate::tr!("Functions cannot be saved").into_owned());
    }
    let take = |budget: &mut usize, bytes: usize| {
        *budget = budget.checked_sub(bytes).ok_or_else(|| crate::tr!("The value is too large").into_owned())?;
        Ok::<(), String>(())
    };
    take(budget, 8)?;
    Ok(if value.is_unit() {
        Value::Null
    } else if let Ok(flag) = value.as_bool() {
        Value::Bool(flag)
    } else if let Ok(number) = value.as_int() {
        Value::from(number)
    } else if let Ok(number) = value.as_float() {
        Number::from_f64(number).map_or(Value::Null, Value::Number)
    } else if let Ok(array) = value.as_array_ref() {
        let mut out = Vec::with_capacity(array.len().min(1024));
        for item in array.iter() {
            out.push(to_json(item, depth + 1, budget)?);
        }
        Value::Array(out)
    } else if let Ok(map) = value.as_map_ref() {
        let mut out = serde_json::Map::new();
        for (key, item) in map.iter() {
            take(budget, key.len())?;
            out.insert(key.to_string(), to_json(item, depth + 1, budget)?);
        }
        Value::Object(out)
    } else if let Ok(text) = value.as_immutable_string_ref() {
        take(budget, text.len())?;
        Value::String(text.to_string())
    } else if let Ok(blob) = value.as_blob_ref() {
        take(budget, blob.len().saturating_mul(4))?;
        Value::Array(blob.iter().map(|&b| Value::from(b)).collect())
    } else {
        let text = value.to_string();
        take(budget, text.len())?;
        Value::String(text)
    })
}

pub(super) fn from_json(value: &Value) -> Dynamic {
    match value {
        Value::Null => Dynamic::UNIT,
        Value::Bool(flag) => Dynamic::from(*flag),
        Value::Number(number) => match number.as_i64() {
            Some(n) => Dynamic::from(n as INT),
            None => Dynamic::from(number.as_f64().unwrap_or_default()),
        },
        Value::String(text) => Dynamic::from(text.clone()),
        Value::Array(items) => Dynamic::from(items.iter().map(from_json).collect::<Array>()),
        Value::Object(map) => {
            Dynamic::from(map.iter().map(|(k, v)| (k.as_str().into(), from_json(v))).collect::<Map>())
        }
    }
}
