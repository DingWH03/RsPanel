//! Shared pure database contract helpers used by both the non-privileged server
//! and the privileged agent/database crate (no host I/O here).
use serde::{Deserialize, Serialize};

pub const ENGINES: &[&str] = &["mysql", "postgresql", "redis"];

pub fn normalize_engine(engine: &str) -> Option<&'static str> {
    match engine.trim().to_ascii_lowercase().as_str() {
        "mysql" | "mariadb" => Some("mysql"),
        "postgresql" | "postgres" => Some("postgresql"),
        "redis" => Some("redis"),
        _ => None,
    }
}

pub fn default_port(engine: &str) -> u16 {
    match normalize_engine(engine) {
        Some("mysql") => 3306,
        Some("postgresql") => 5432,
        _ => 6379,
    }
}

pub fn default_admin_user(engine: &str) -> &'static str {
    match normalize_engine(engine) {
        Some("mysql") => "root",
        Some("postgresql") => "postgres",
        _ => "default",
    }
}

pub fn valid_identifier(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

pub fn valid_password(password: &str) -> bool {
    (8..=256).contains(&password.len())
        && !password
            .chars()
            .any(|c| c == '\n' || c == '\r' || c == '\0' || c.is_control())
}

pub fn valid_user_host(host: &str) -> bool {
    !host.is_empty()
        && host.len() <= 128
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '%' | ':' | '-'))
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GrantSpec {
    pub database: String,
    pub privileges: Vec<String>,
}

pub fn validate_grants(grants: &[GrantSpec]) -> Result<(), String> {
    if grants.len() > 32 {
        return Err("too many grants".into());
    }
    for g in grants {
        if !valid_identifier(&g.database) {
            return Err("invalid database name in grants".into());
        }
        if g.privileges.is_empty() || g.privileges.len() > 32 {
            return Err("each grant requires 1-32 privileges".into());
        }
        for p in &g.privileges {
            if p.is_empty()
                || p.len() > 64
                || !p
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == ' ')
            {
                return Err(format!("invalid privilege: {p}"));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_database_contract_validation() {
        assert_eq!(normalize_engine("mariadb"), Some("mysql"));
        assert_eq!(default_port("postgresql"), 5432);
        assert_eq!(default_admin_user("redis"), "default");
        assert!(valid_identifier("app_db"));
        assert!(!valid_identifier("bad;db"));
        assert!(valid_password("StrongPass123!"));
        assert!(!valid_password("short"));
        assert!(valid_user_host("localhost"));
        assert!(!valid_user_host("bad host"));
        let grants = vec![GrantSpec {
            database: "app".into(),
            privileges: vec!["SELECT".into()],
        }];
        assert!(validate_grants(&grants).is_ok());
        let bad = vec![GrantSpec {
            database: "bad;db".into(),
            privileges: vec!["SELECT".into()],
        }];
        assert!(validate_grants(&bad).is_err());
    }
}
