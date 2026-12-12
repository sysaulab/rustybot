use serde::{Deserialize, Serialize};
use std::fmt;
use uuid::Uuid;

macro_rules! id_newtype {
    ($name:ident, $ctor:expr) => {
        #[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(pub Uuid);

        impl $name {
            pub fn new() -> Self {
                Self($ctor)
            }
            pub fn from_uuid(u: Uuid) -> Self {
                Self(u)
            }
            pub fn as_bytes(&self) -> &[u8; 16] {
                self.0.as_bytes()
            }
            pub fn to_bytes(self) -> [u8; 16] {
                *self.0.as_bytes()
            }
            pub fn from_bytes(b: &[u8]) -> Option<Self> {
                Uuid::from_slice(b).ok().map(Self)
            }
            pub fn parse(s: &str) -> Result<Self, uuid::Error> {
                Uuid::parse_str(s).map(Self)
            }
        }

        impl Default for $name {
            fn default() -> Self {
                Self(Uuid::nil())
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}", self.0)
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}", self.0)
            }
        }
    };
}

id_newtype!(TenantId, Uuid::now_v7());
id_newtype!(SessionId, Uuid::now_v7());
id_newtype!(NodeId, Uuid::now_v7());

impl TenantId {
    /// Stable tenant for tests and the single-user spike.
    pub fn fixed(byte: u8) -> Self {
        let mut b = [0u8; 16];
        b[0] = byte;
        Self(Uuid::from_bytes(b))
    }

    /// Stable tenant derived from a human name (UUIDv5). This is the bridge
    /// from a desktop username/profile to the tenant-scoped store and is also
    /// what a service edge would use when resolving an authenticated user.
    pub fn from_name(name: &str) -> Self {
        Self(Uuid::new_v5(&Uuid::NAMESPACE_OID, name.as_bytes()))
    }
}

impl SessionId {
    pub fn fixed(byte: u8) -> Self {
        let mut b = [0u8; 16];
        b[15] = byte;
        Self(Uuid::from_bytes(b))
    }
}

/// Deterministic node ids for generated fixtures (not time ordered).
impl NodeId {
    pub fn fixed(index: u64) -> Self {
        let mut b = [0u8; 16];
        b[8..16].copy_from_slice(&index.to_be_bytes());
        Self(Uuid::from_bytes(b))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_bytes() {
        let t = TenantId::new();
        assert_eq!(TenantId::from_bytes(t.as_bytes()), Some(t));
        let n = NodeId::new();
        assert_eq!(NodeId::from_bytes(n.as_bytes()), Some(n));
    }

    #[test]
    fn fixed_is_stable() {
        assert_eq!(NodeId::fixed(7), NodeId::fixed(7));
        assert_ne!(NodeId::fixed(7), NodeId::fixed(8));
    }

    #[test]
    fn tenant_from_name_is_stable_and_distinct() {
        assert_eq!(TenantId::from_name("local"), TenantId::from_name("local"));
        assert_ne!(TenantId::from_name("alice"), TenantId::from_name("bob"));
    }
}
