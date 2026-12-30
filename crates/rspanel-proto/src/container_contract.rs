//! Shared pure container contract validation used by the non-privileged server,
//! the privileged container adapter and the agent shell/exec wrapper. No host I/O.

pub fn valid_container_ref(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && !id.starts_with('-')
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

pub fn valid_image_ref(image: &str) -> bool {
    !image.is_empty()
        && image.len() <= 512
        && !image.starts_with('-')
        && image
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | ':' | '.' | '_' | '-' | '@'))
}

pub fn valid_resource_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

pub fn valid_registry(registry: &str) -> bool {
    !registry.is_empty()
        && registry.len() <= 255
        && !registry.starts_with('-')
        && !registry.contains("://")
        && registry
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | ':' | '-' | '[' | ']'))
}

pub fn valid_log_size(size: &str) -> bool {
    let s = size.trim();
    if s.is_empty() || s.len() > 16 {
        return false;
    }
    let digits = s.trim_end_matches(['k', 'K', 'm', 'M', 'g', 'G']);
    !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit())
}

pub fn valid_mirror_url(url: &str) -> bool {
    let s = url.trim();
    !s.is_empty()
        && s.len() <= 512
        && s.starts_with("https://")
        && !s.chars().any(|c| c.is_whitespace() || c.is_control())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_container_references_resources_and_registries() {
        assert!(valid_container_ref("web-1.2"));
        assert!(!valid_container_ref("-rm"));
        assert!(!valid_container_ref("bad;id"));
        assert!(valid_image_ref(
            "registry.example.com:5000/ns/app:1.0@sha256:abc"
        ));
        assert!(!valid_image_ref("bad image"));
        assert!(valid_resource_name("appnet_1"));
        assert!(!valid_resource_name("../bad"));
        assert!(valid_registry("registry.example.com:5000"));
        assert!(!valid_registry("https://registry.example.com"));
        assert!(valid_log_size("10m"));
        assert!(!valid_log_size("10mb"));
        assert!(valid_mirror_url("https://mirror.example.com"));
        assert!(!valid_mirror_url("http://mirror.example.com"));
    }
}
