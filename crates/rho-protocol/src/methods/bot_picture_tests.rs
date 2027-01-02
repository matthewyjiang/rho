use super::*;
use crate::{BotAddParams, BotSetParams};
use pretty_assertions::assert_eq;
use serde_json::{from_value, json, to_value};

#[test]
fn pictures_are_bounded_after_base64_decoding_and_opt_in_only() {
    let old = json!({"bot_id":"a", "name":"Pip"});
    let params: BotSetParams = from_value(old.clone()).unwrap();
    assert!(!params.on_discord);
    assert_eq!(to_value(params).unwrap(), old);
    let mut bytes = vec![0xff; BotPicture::MAX_BYTES];
    let picture = BotPicture::new(bytes.clone()).unwrap();
    let wire = to_value(&picture).unwrap();
    assert_eq!(wire, json!(STANDARD.encode(&bytes)));
    assert_eq!(from_value::<BotPicture>(wire).unwrap(), picture);
    bytes.push(0);
    let large =
        json!({"bot_id":"a", "name":"Pip", "face":"chat", "picture":STANDARD.encode(bytes)});
    assert!(from_value::<BotAddParams>(large.clone()).is_err());
    assert!(from_value::<BotSetParams>(large).is_err());
}
