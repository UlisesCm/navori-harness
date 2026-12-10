//! Shared by the test binaries that split a slow corpus loop into `#[test]` shards, so libtest
//! runs the slices in parallel.

#![allow(dead_code, reason = "each test binary uses a part of it")]

/// A slice of a corpus: item `i` belongs to the shard `i % count == index`. The slices of one
/// corpus are disjoint and exhaustive.
#[derive(Clone, Copy)]
pub struct Shard {
    pub index: usize,
    pub count: usize,
}

impl Shard {
    /// The whole corpus.
    pub const ALL: Self = Self { index: 0, count: 1 };

    pub fn has(self, item: usize) -> bool {
        item % self.count == self.index
    }

    /// The items of `all` in this shard, each with its index in `all`.
    pub fn of<T: Clone>(self, all: &[T]) -> Vec<(usize, T)> {
        all.iter()
            .enumerate()
            .filter(|&(index, _)| self.has(index))
            .map(|(index, item)| (index, item.clone()))
            .collect()
    }
}

/// One `#[test]` per `name => index`, each running `$body` with `$shard` bound to that slice of
/// `$count`.
macro_rules! sharded {
    ($count:expr, |$shard:ident| $body:expr; $($name:ident => $index:expr),* $(,)?) => {
        $(
            #[test]
            fn $name() -> Result<(), Box<dyn std::error::Error>> {
                let $shard = common::Shard { index: $index, count: $count };
                $body
            }
        )*
    };
}
