//! The chrome-headless-shell build this release of rho downloads, and the
//! sha256 and size of each platform's archive. Chrome for Testing publishes
//! no checksums, so `scripts/pin_chrome_headless_shell.py` streams each
//! archive once and writes this block. Rerun it to move the pin.

use super::{PinnedArchive, Platform};

// BEGIN pin: written by scripts/pin_chrome_headless_shell.py
pub const VERSION: &str = "158.0.8127.88";

pub(super) fn archive(platform: Platform) -> PinnedArchive {
    match platform {
        Platform::Linux64 => PinnedArchive {
            sha256: "63401333cc587645bfaeea7f0c90958b327d249251e23954a47f30112ca23d5b",
            size: 132_091_593,
        },
        Platform::LinuxArm64 => PinnedArchive {
            sha256: "9f89b7ef6574e4bbf6ddda9f17f1fab5626e93d6f7d852653232d0d3554df975",
            size: 129_942_265,
        },
        Platform::MacArm64 => PinnedArchive {
            sha256: "69320f6869c4defbbdac8b8fa83aef65dc63975e83bbd06899b75dbea5c464b3",
            size: 105_060_087,
        },
        Platform::MacX64 => PinnedArchive {
            sha256: "dc1ac31965cb2ec7794aed8c66127aceea304ae15353cd56fc4b8bde44091548",
            size: 112_314_759,
        },
        Platform::Win64 => PinnedArchive {
            sha256: "e935ea2d4633495b5e9ab7bc66bcd982806329c0ee9ecbafc1ac9596a3b34cdb",
            size: 127_879_225,
        },
    }
}
// END pin
