//! Pure system toolbox contracts shared by server, agent and host adapters.

pub const PRUNE_KINDS: &[&str] = &["containers", "images", "volumes", "networks"];

pub fn valid_timezone_syntax(tz: &str) -> bool {
    if tz.is_empty()
        || tz.len() > 64
        || tz.starts_with('/')
        || tz.ends_with('/')
        || tz.contains("..")
    {
        return false;
    }
    tz.split('/').all(|part| {
        !part.is_empty()
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '+' | '-'))
    })
}

pub fn valid_prune_kind(kind: &str) -> bool {
    PRUNE_KINDS.contains(&kind)
}

pub fn valid_journal_days(days: u32) -> bool {
    (1..=365).contains(&days)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_toolbox_inputs() {
        assert!(valid_timezone_syntax("UTC"));
        assert!(valid_timezone_syntax("America/Argentina/Buenos_Aires"));
        assert!(!valid_timezone_syntax("../etc/passwd"));
        assert!(!valid_timezone_syntax("/UTC"));
        assert!(!valid_timezone_syntax("Europe//Berlin"));
        assert!(valid_prune_kind("volumes"));
        assert!(!valid_prune_kind("all"));
        assert!(valid_journal_days(7));
        assert!(!valid_journal_days(0));
        assert!(!valid_journal_days(366));
    }
}
