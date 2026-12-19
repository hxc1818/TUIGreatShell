//! Human-friendly, unique agent names made of two or three words.

use std::collections::HashSet;
use std::time::{SystemTime, UNIX_EPOCH};

const ADJECTIVES: &[&str] = &[
    "amber", "brisk", "calm", "daring", "eager", "fuzzy", "gentle", "hollow", "icy", "jolly",
    "keen", "lucky", "mellow", "nimble", "olive", "plain", "quick", "rusty", "silent", "tidy",
    "umber", "vivid", "warm", "young",
];

const NOUNS: &[&str] = &[
    "badger", "comet", "delta", "ember", "fox", "glade", "harbor", "ivy", "juniper", "kite",
    "lark", "meadow", "otter", "pine", "quartz", "raven", "sparrow", "tide", "vale", "willow",
];

/// Allocates unique, human-friendly agent names.
#[derive(Debug)]
pub struct NameAllocator {
    state: u64,
    used: HashSet<String>,
}

impl NameAllocator {
    pub fn new() -> Self {
        let seed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos() as u64)
            .unwrap_or(0x9e37_79b9_7f4a_7c15);
        Self {
            state: seed | 1,
            used: HashSet::new(),
        }
    }

    /// xorshift64* step.
    fn next_random(&mut self) -> u64 {
        let mut value = self.state;
        value ^= value >> 12;
        value ^= value << 25;
        value ^= value >> 27;
        self.state = value;
        value.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    fn pick(list: &[&'static str], random: u64) -> &'static str {
        list[(random % list.len() as u64) as usize]
    }

    /// Allocate a name that has not been used in this session.
    pub fn allocate(&mut self) -> String {
        loop {
            let adjective = Self::pick(ADJECTIVES, self.next_random());
            let noun = Self::pick(NOUNS, self.next_random());
            let name = if self.next_random().is_multiple_of(2) {
                format!("{adjective}-{noun}")
            } else {
                let second = Self::pick(NOUNS, self.next_random());
                format!("{adjective}-{noun}-{second}")
            };
            if self.used.insert(name.clone()) {
                return name;
            }
        }
    }
}

impl Default for NameAllocator {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allocates_unique_names() {
        let mut allocator = NameAllocator::new();
        let names: Vec<String> = (0..100).map(|_| allocator.allocate()).collect();
        let unique: HashSet<&String> = names.iter().collect();
        assert_eq!(unique.len(), names.len());
        assert!(names.iter().all(|name| name.split('-').count() >= 2));
    }
}
