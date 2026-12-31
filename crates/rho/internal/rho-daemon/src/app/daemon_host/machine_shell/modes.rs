//! Private modes at the start of the retained bytes, not at the live edge.
//! Only consume bytes leaving the ring. A control split at the boundary may
//! be lost, but never include program-supplied control text in the snapshot.
use std::collections::BTreeSet;

pub(super) struct Modes {
    enabled: BTreeSet<u16>,
    sequence: Vec<u8>,
}

impl Default for Modes {
    fn default() -> Self {
        Self {
            enabled: BTreeSet::from([25]),
            sequence: Vec::new(),
        }
    }
}

impl Modes {
    pub(super) fn enabled(&self) -> Vec<u16> {
        self.enabled.iter().copied().collect()
    }

    pub(super) fn advance(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            if byte == 0x1b {
                self.sequence.clear();
                self.sequence.push(byte);
                continue;
            }
            if self.sequence.is_empty() {
                continue;
            }
            match (self.sequence.as_slice(), byte) {
                (b"\x1b", b'c') => self.enabled = BTreeSet::from([25]),
                (b"\x1b", b'[') | (b"\x1b[", b'?' | b'!') => {
                    self.sequence.push(byte);
                    continue;
                }
                (b"\x1b[!", b'p') => {
                    self.enabled.remove(&1);
                    self.enabled.insert(25);
                }
                ([0x1b, b'[', b'?', ..], b'0'..=b'9' | b';') if self.sequence.len() < 64 => {
                    self.sequence.push(byte);
                    continue;
                }
                ([0x1b, b'[', b'?', params @ ..], b'h' | b'l') => {
                    for param in params.split(|&b| b == b';') {
                        let Ok(mode) = std::str::from_utf8(param).expect("digits").parse::<u16>()
                        else {
                            continue;
                        };
                        let group: &[u16] = match mode {
                            1000 | 1002 | 1003 => &[1000, 1002, 1003],
                            1005 | 1006 => &[1005, 1006],
                            1 | 25 | 1004 | 1049 | 2004 => &[],
                            _ => continue,
                        };
                        if byte == b'h' {
                            for other in group {
                                self.enabled.remove(other);
                            }
                            self.enabled.insert(mode);
                        } else {
                            self.enabled.remove(&mode);
                        }
                    }
                }
                _ => {}
            }
            self.sequence.clear();
        }
    }
}
