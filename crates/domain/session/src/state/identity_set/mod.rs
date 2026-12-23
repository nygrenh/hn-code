//! Shared identity set with path-copy updates bounded by the 128-bit ID width.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::sync::Arc;

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(super) struct IdentitySet(Option<Arc<Node>>);

#[derive(Clone, Debug, Eq, PartialEq)]
enum Node {
    Leaf(u128),
    Branch {
        bit: u32,
        zero: Arc<Self>,
        one: Arc<Self>,
    },
}

impl IdentitySet {
    pub(super) fn contains(&self, bytes: &[u8; 16]) -> bool {
        let key = u128::from_be_bytes(*bytes);
        self.0
            .as_deref()
            .is_some_and(|node| node.leaf_for(key) == key)
    }

    pub(super) fn insert(&mut self, bytes: &[u8; 16]) {
        let key = u128::from_be_bytes(*bytes);
        let Some(root) = &mut self.0 else {
            self.0 = Some(Arc::new(Node::Leaf(key)));
            return;
        };
        let existing = root.leaf_for(key);
        if key != existing {
            let bit = (key ^ existing).leading_zeros();
            Node::insert_at(root, key, bit);
        }
    }
}

impl Node {
    fn leaf_for(&self, key: u128) -> u128 {
        match self {
            Self::Leaf(value) => *value,
            Self::Branch { bit, zero, one } => {
                if bit_set(key, *bit) {
                    one.leaf_for(key)
                } else {
                    zero.leaf_for(key)
                }
            }
        }
    }

    fn insert_at(node: &mut Arc<Self>, key: u128, difference: u32) {
        if let Self::Branch { bit, .. } = node.as_ref()
            && *bit < difference
            && let Self::Branch { bit, zero, one } = Arc::make_mut(node)
        {
            let child = if bit_set(key, *bit) { one } else { zero };
            Self::insert_at(child, key, difference);
            return;
        }
        let leaf = Arc::new(Self::Leaf(key));
        let existing = Arc::clone(node);
        let (zero, one) = if bit_set(key, difference) {
            (existing, leaf)
        } else {
            (leaf, existing)
        };
        *node = Arc::new(Self::Branch {
            bit: difference,
            zero,
            one,
        });
    }
}

/// A differing bit is in 0..128 because it comes from distinct keys.
fn bit_set(key: u128, bit: u32) -> bool {
    key & (1u128 << (127 - bit)) != 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compressed_set_shares_history_and_only_copies_one_path() {
        fn count(node: &Node) -> usize {
            match node {
                Node::Leaf(_) => 1,
                Node::Branch { zero, one, .. } => 1 + count(zero) + count(one),
            }
        }

        fn count_shared(before: &Arc<Node>, after: &Arc<Node>, shared: &mut usize) {
            if Arc::ptr_eq(before, after) {
                *shared += count(before);
            } else if let (
                Node::Branch {
                    bit: a,
                    zero: az,
                    one: ao,
                },
                Node::Branch {
                    bit: b,
                    zero: bz,
                    one: bo,
                },
            ) = (before.as_ref(), after.as_ref())
            {
                if a == b {
                    count_shared(az, bz, shared);
                    count_shared(ao, bo, shared);
                } else if a > b {
                    count_shared(before, bz, shared);
                    count_shared(before, bo, shared);
                }
            }
        }

        let mut set = IdentitySet::default();
        for key in 0u128..10_000 {
            set.insert(&key.to_be_bytes());
        }
        let clone = set.clone();
        let base = clone.0.as_ref().unwrap();
        assert!(Arc::ptr_eq(set.0.as_ref().unwrap(), base));
        assert_eq!(count(base), 19_999);
        set.insert(&10_000u128.to_be_bytes());
        assert_eq!(count(set.0.as_ref().unwrap()), 20_001);
        assert!(set.contains(&10_000u128.to_be_bytes()));
        assert!(!clone.contains(&10_000u128.to_be_bytes()));
        let mut shared = 0;

        count_shared(base, set.0.as_ref().unwrap(), &mut shared);
        assert!(shared >= 19_999 - 128, "shared {shared} nodes");
        eprintln!(
            "identity set: {} nodes, {} bytes per node payload, {shared} unchanged nodes after one insertion",
            count(base),
            std::mem::size_of::<Node>()
        );
    }

    #[test]
    fn copied_set_keeps_previous_versions_and_order_independent_equality() {
        let keys = [0u128, 1, 23, 1 << 127, u128::MAX];
        let mut set = IdentitySet::default();
        for key in keys {
            set.insert(&key.to_be_bytes());
        }
        let before = set.clone();
        let new_key = 42u128.to_be_bytes();
        set.insert(&new_key);
        assert!(set.contains(&new_key));
        assert!(!before.contains(&new_key));
        let mut reverse = IdentitySet::default();
        for key in keys.into_iter().rev() {
            reverse.insert(&key.to_be_bytes());
            assert!(before.contains(&key.to_be_bytes()));
        }
        assert_eq!(before, reverse);
    }
}
