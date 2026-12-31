//! Canonical plugin capability catalog shared by the plugin manifest validator
//! and the server-side capability proxy. Only low-risk read-only capabilities
//! are exposed to plugins.

#[derive(Debug, Clone, Copy)]
pub struct CapabilityMethod {
    pub method: &'static str,
    pub agent_method: &'static str,
}

#[derive(Debug, Clone, Copy)]
pub struct CapabilitySpec {
    pub id: &'static str,
    /// User permission that must be present in addition to the plugin grant.
    pub user_permission: &'static str,
    pub methods: &'static [CapabilityMethod],
}

const METRICS_METHODS: &[CapabilityMethod] = &[
    CapabilityMethod {
        method: "host.metrics.snapshot",
        agent_method: "host.metrics.snapshot",
    },
    CapabilityMethod {
        method: "host.metrics.range",
        agent_method: "host.metrics.range",
    },
];

const CONTAINER_METHODS: &[CapabilityMethod] = &[
    CapabilityMethod {
        method: "containers.status",
        agent_method: "containers.status",
    },
    CapabilityMethod {
        method: "containers.list",
        agent_method: "containers.list",
    },
    CapabilityMethod {
        method: "containers.stats",
        agent_method: "containers.stats",
    },
];

const SITE_METHODS: &[CapabilityMethod] = &[
    CapabilityMethod {
        method: "sites.list_servers",
        agent_method: "sites.list_servers",
    },
    CapabilityMethod {
        method: "sites.status",
        agent_method: "sites.status",
    },
];

const DATABASE_METHODS: &[CapabilityMethod] = &[
    CapabilityMethod {
        method: "databases.capabilities",
        agent_method: "databases.capabilities",
    },
    CapabilityMethod {
        method: "databases.test_connection",
        agent_method: "databases.test_connection",
    },
    CapabilityMethod {
        method: "databases.test_auth",
        agent_method: "databases.test_auth",
    },
    CapabilityMethod {
        method: "databases.list_databases",
        agent_method: "databases.list_databases",
    },
    CapabilityMethod {
        method: "databases.list_users",
        agent_method: "databases.list_users",
    },
];

pub const CAPABILITIES: &[CapabilitySpec] = &[
    CapabilitySpec {
        id: "host.metrics.read",
        user_permission: "host:read",
        methods: METRICS_METHODS,
    },
    CapabilitySpec {
        id: "containers.read",
        user_permission: "containers:read",
        methods: CONTAINER_METHODS,
    },
    CapabilitySpec {
        id: "sites.read",
        user_permission: "sites:read",
        methods: SITE_METHODS,
    },
    CapabilitySpec {
        id: "databases.read",
        user_permission: "databases:read",
        methods: DATABASE_METHODS,
    },
];

pub fn get(id: &str) -> Option<&'static CapabilitySpec> {
    CAPABILITIES.iter().find(|c| c.id == id)
}

pub fn resolve_method(capability_id: &str, method: &str) -> Option<&'static str> {
    get(capability_id)?
        .methods
        .iter()
        .find(|m| m.method == method)
        .map(|m| m.agent_method)
}

pub fn permission_for(capability_id: &str) -> Option<&'static str> {
    get(capability_id).map(|c| c.user_permission)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_only_exposes_known_read_only_methods() {
        assert_eq!(
            resolve_method("host.metrics.read", "host.metrics.snapshot"),
            Some("host.metrics.snapshot")
        );
        assert_eq!(resolve_method("containers.read", "containers.remove"), None);
        assert_eq!(permission_for("sites.read"), Some("sites:read"));
        assert!(get("host.metrics.list").is_none());
        for cap in CAPABILITIES {
            assert!(!cap.methods.is_empty());
            assert!(!cap.user_permission.is_empty());
        }
    }
}
