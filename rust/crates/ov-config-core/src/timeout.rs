use std::path::Path;

use serde_json::Value;

use crate::error::ConfigError;

pub const TIMEOUT_KEYS: [&str; 4] = ["connect", "read", "write", "pool"];

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Timeouts {
    pub connect: f64,
    pub read: f64,
    pub write: f64,
    pub pool: f64,
}

impl Default for Timeouts {
    fn default() -> Self {
        Self {
            connect: 5.0,
            read: 180.0,
            write: 30.0,
            pool: 240.0,
        }
    }
}

impl Timeouts {
    pub fn to_json(&self) -> Value {
        serde_json::json!({
            "connect": self.connect,
            "read": self.read,
            "write": self.write,
            "pool": self.pool,
        })
    }
}

pub fn load_timeouts(config_dir: &Path) -> Result<Timeouts, ConfigError> {
    let path = config_dir.join("timeouts.json");
    let mut timeouts = Timeouts::default();

    if !path.is_file() {
        return Ok(timeouts);
    }

    let text = std::fs::read_to_string(&path).map_err(|source| ConfigError::io(&path, source))?;
    let value: Value =
        serde_json::from_str(&text).map_err(|source| ConfigError::parse(&path, source))?;

    if let Value::Object(object) = value {
        for key in TIMEOUT_KEYS {
            if let Some(Value::Number(number)) = object.get(key) {
                if let Some(parsed) = number.as_f64() {
                    match key {
                        "connect" => timeouts.connect = parsed,
                        "read" => timeouts.read = parsed,
                        "write" => timeouts.write = parsed,
                        "pool" => timeouts.pool = parsed,
                        _ => {}
                    }
                }
            }
        }
    }

    Ok(timeouts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_python_reference() {
        let timeouts = Timeouts::default();
        assert_eq!(timeouts.connect, 5.0);
        assert_eq!(timeouts.read, 180.0);
        assert_eq!(timeouts.write, 30.0);
        assert_eq!(timeouts.pool, 240.0);
    }

    #[test]
    fn numeric_overrides_are_applied() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("timeouts.json");
        std::fs::write(&path, r#"{"connect": 2, "read": "ignored"}"#).unwrap();

        let timeouts = load_timeouts(temp.path()).unwrap();
        assert_eq!(timeouts.connect, 2.0);
        assert_eq!(timeouts.read, 180.0);
    }
}
