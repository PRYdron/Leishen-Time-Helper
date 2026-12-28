use std::fmt;
use std::ptr;

/// Volatile-zeroized in-memory secret token.
/// Never implements serialization, Display, or raw Debug so tokens can never leak to disk, IPC, or logs.
#[derive(Clone, Default)]
pub struct SecretToken {
    bytes: Vec<u8>,
}

impl SecretToken {
    pub fn new(raw: impl AsRef<str>) -> Self {
        Self {
            bytes: raw.as_ref().as_bytes().to_vec(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    pub fn expose(&self) -> &str {
        std::str::from_utf8(&self.bytes).unwrap_or("")
    }

    pub fn clear(&mut self) {
        for b in &mut self.bytes {
            unsafe {
                ptr::write_volatile(b, 0);
            }
        }
        self.bytes.clear();
    }
}

impl PartialEq for SecretToken {
    fn eq(&self, other: &Self) -> bool {
        if self.bytes.len() != other.bytes.len() {
            return false;
        }
        let mut diff = 0u8;
        for (a, b) in self.bytes.iter().zip(other.bytes.iter()) {
            diff |= a ^ b;
        }
        diff == 0
    }
}

impl Eq for SecretToken {}

impl Drop for SecretToken {
    fn drop(&mut self) {
        self.clear();
    }
}

impl fmt::Debug for SecretToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SecretToken(<redacted:{}>)", self.bytes.len())
    }
}

/// Redacts sensitive credential fields before any diagnostic or log output.
pub fn redact_sensitive(input: &str) -> String {
    let mut out = input.to_string();
    for key in ["account_token", "token", "password", "mobile", "username"] {
        let needle = format!("\"{}\"", key);
        let mut search_from = 0;
        while let Some(rel) = out[search_from..].find(&needle) {
            let idx = search_from + rel + needle.len();
            if let Some(colon_rel) = out[idx..].find(':') {
                let val_start = idx + colon_rel + 1;
                let trimmed = out[val_start..].trim_start();
                let ws_len = out[val_start..].len() - trimmed.len();
                let real_start = val_start + ws_len;
                if trimmed.starts_with('"') {
                    if let Some(end_q) = trimmed[1..].find('"') {
                        let real_end = real_start + 1 + end_q + 1;
                        out.replace_range(real_start..real_end, "\"<REDACTED>\"");
                        search_from = real_start + 12;
                        continue;
                    }
                }
            }
            search_from = idx;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_token_redacts_debug_and_clears() {
        let mut t = SecretToken::new("super_secret_token_123");
        assert_eq!(format!("{:?}", t), "SecretToken(<redacted:22>)");
        assert!(!format!("{:?}", t).contains("super_secret"));
        t.clear();
        assert!(t.is_empty());
    }

    #[test]
    fn redact_sensitive_strips_token() {
        let line = r#"{"game_name":"CS2","account_token":"abcdef123456","free":false}"#;
        let clean = redact_sensitive(line);
        assert!(!clean.contains("abcdef123456"));
        assert!(clean.contains("\"<REDACTED>\""));
    }
}
