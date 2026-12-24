use pretty_assertions::assert_eq;
use rho_protocol::{DaemonId, PairingCode};

use super::{CodeRefused, DeviceName, PairingCodeSet, TakenCode};

/// The time every test starts at, in Unix seconds.
const MINTED_AT: u64 = 1_800_000_000;

/// Two daemon ids.
const NAS: &str = "67e55044-10b1-426f-9247-bb680e5fe0c8";
const OTHER: &str = "0b4e7a1c-2d3f-4a5b-8c6d-7e8f9a0b1c2d";

fn machine(id: &str) -> DaemonId {
    DaemonId::new(id).unwrap()
}

/// A well-formed code no set issued.
fn unknown_code() -> PairingCode {
    "rho_code_00000000000000000000000000000000".parse().unwrap()
}

// Covers: a code redeems once, as the name it was minted with, and is gone
// after, so a second redeem of the same code, which a replay or a second
// device would make, pairs nothing. The store holds only its hash.
// Owner: daemon_http::pairing_codes.
#[test]
fn a_code_redeems_once() {
    let mut codes = PairingCodeSet::default();
    let named = codes
        .mint(DeviceName::chosen("laptop".to_owned()).unwrap(), MINTED_AT)
        .unwrap();
    let unnamed = codes.mint(DeviceName::FromDevice, MINTED_AT).unwrap();
    let saved = serde_json::to_string(&codes).unwrap();
    assert!(!saved.contains(named.code.secret()), "{saved}");
    assert_ne!(named.code, unnamed.code);

    let later = MINTED_AT + 1;
    assert_eq!(
        [
            codes.take(&named.code, later),
            codes.take(&unnamed.code, later),
            codes.take(&named.code, later),
            codes.take(&unknown_code(), later),
        ],
        [
            Ok(TakenCode::Direct(DeviceName::Chosen("laptop".to_owned()))),
            Ok(TakenCode::Direct(DeviceName::FromDevice)),
            Err(CodeRefused::Unknown),
            Err(CodeRefused::Unknown),
        ]
    );
    assert_eq!(codes, PairingCodeSet::default());
}

// Covers: a code is good for exactly 10 minutes on the clock it is given,
// an expired one is refused as expired and dies when presented, and every
// change prunes the other expired codes so the set does not grow.
// Owner: daemon_http::pairing_codes.
#[test]
fn a_code_expires_after_ten_minutes_and_expired_codes_are_pruned() {
    let expiry = MINTED_AT + 10 * 60;
    let mut codes = PairingCodeSet::default();
    let last_second = codes.mint(DeviceName::FromDevice, MINTED_AT).unwrap();
    let expired = codes.mint(DeviceName::FromDevice, MINTED_AT).unwrap();
    let pruned = codes.mint(DeviceName::FromDevice, MINTED_AT).unwrap();
    assert_eq!(last_second.expires_at, expiry);
    assert_eq!(
        codes.take(&last_second.code, expiry - 1),
        Ok(TakenCode::Direct(DeviceName::FromDevice))
    );
    assert_eq!(codes.take(&expired.code, expiry), Err(CodeRefused::Expired));
    // Presenting the expired code pruned the third one, expired as well.
    assert_eq!(codes.take(&pruned.code, expiry), Err(CodeRefused::Unknown));

    let stale = codes.mint(DeviceName::FromDevice, MINTED_AT).unwrap();
    let fresh = codes.mint(DeviceName::FromDevice, expiry).unwrap();
    assert_eq!(fresh.pruned, 1);
    assert_eq!(
        [
            codes.take(&stale.code, expiry),
            codes.take(&fresh.code, expiry),
        ],
        [
            Err(CodeRefused::Unknown),
            Ok(TakenCode::Direct(DeviceName::FromDevice))
        ]
    );
}

// Covers: a name chosen at pairing is refused before any code is minted
// when `rho daemon token` would refuse it, so no code carries a name the
// redeem could not give a token.
// Owner: daemon_http::pairing_codes.
#[test]
fn a_chosen_name_is_checked_before_minting() {
    for bad in ["", "has space", "bad/slash", &"a".repeat(65)] {
        assert!(DeviceName::chosen(bad.to_owned()).is_err(), "{bad:?}");
    }
}

// Covers: a code is refused for what it was not minted for, a link code
// presented to pair a device and a device's code presented to link a
// machine, and dies all the same, so it cannot be tried the other way. A
// link code minted for a machine a linked machine vouched for links only
// that machine: another presenting it is refused, and spends it.
// Owner: daemon_http::pairing_codes.
#[test]
fn a_code_redeems_only_for_what_it_was_minted_for() {
    let (nas, other) = (machine(NAS), machine(OTHER));
    let mut codes = PairingCodeSet::default();
    let link = codes.mint_link(MINTED_AT).unwrap();
    let device = codes.mint(DeviceName::FromDevice, MINTED_AT).unwrap();
    let for_nas = codes.mint_link_for(nas.clone(), MINTED_AT).unwrap();
    let later = MINTED_AT + 1;
    assert_eq!(
        (
            codes.take(&link.code, later),
            codes.take_link(&device.code, &nas, later),
            codes.take_link(&link.code, &nas, later),
            codes.take(&device.code, later),
            codes.take_link(&for_nas.code, &other, later),
            codes.take_link(&for_nas.code, &nas, later),
        ),
        (
            Err(CodeRefused::ForLink),
            Err(CodeRefused::ForDevice),
            Err(CodeRefused::Unknown),
            Err(CodeRefused::Unknown),
            Err(CodeRefused::ForAnotherMachine),
            Err(CodeRefused::Unknown),
        )
    );
    let good = codes.mint_link(MINTED_AT).unwrap();
    let good_for_nas = codes.mint_link_for(nas.clone(), MINTED_AT).unwrap();
    assert_eq!(
        (
            codes.take_link(&good.code, &other, later),
            codes.take_link(&good_for_nas.code, &nas, later),
        ),
        (Ok(()), Ok(()))
    );
}

// Covers: a code minted for a device a linked machine vouched for says so
// as it is taken, after the set was saved and read again, so it never
// pairs as a device a person paired here; a device's own code does not.
// Owner: daemon_http::pairing_codes.
#[test]
fn a_vouched_code_is_taken_as_vouched_across_a_save() {
    let mut codes = PairingCodeSet::default();
    let vouched = codes.mint_vouched(MINTED_AT).unwrap();
    let direct = codes.mint(DeviceName::FromDevice, MINTED_AT).unwrap();
    let mut saved: PairingCodeSet =
        serde_json::from_str(&serde_json::to_string(&codes).unwrap()).unwrap();

    assert_eq!(
        [
            saved.take(&vouched.code, MINTED_AT + 1),
            saved.take(&direct.code, MINTED_AT + 1),
        ],
        [
            Ok(TakenCode::Vouched),
            Ok(TakenCode::Direct(DeviceName::FromDevice)),
        ]
    );
}
