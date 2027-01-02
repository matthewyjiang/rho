use super::*;
use crate::methods::{Bot, BotAddParams, BotSetParams, BotState};
use pretty_assertions::assert_eq;
use serde_json::{from_value, json, to_value};

fn look() -> Value {
    json!({"shape":"bear", "material":"metal", "body":"#a8693f", "eyes":"#ffffff", "depth":6})
}

#[test]
fn old_and_new_bots_share_the_face() {
    #[derive(Deserialize)]
    struct OldBot {
        name: String,
        face: BotFace,
    }

    let old = json!({"name":"Pip", "face":"chat"});
    let mut bot: Bot = from_value(old.clone()).unwrap();
    assert_eq!(to_value(&bot).unwrap(), old);
    let custom: BotLook = from_value(look()).unwrap();
    bot.face = custom.face();
    bot.look = Some(custom);
    let wire = to_value(&bot).unwrap();
    assert_eq!(wire["look"], look());
    let legacy: OldBot = from_value(wire).unwrap();
    assert_eq!((legacy.name, legacy.face), ("Pip".into(), BotFace::Chat));
}

#[test]
fn a_future_depth_costs_only_that_bots_look() {
    let mut future = look();
    future["depth"] = json!(9);
    let state: BotState = from_value(json!({"bots":[
        {"id":"a", "bot":{"name":"Kit", "face":"cat", "look":future}},
        {"id":"b", "bot":{"name":"Pip", "face":"chat", "look":look()}}
    ]}))
    .unwrap();
    let first = state.bots[0].bot.as_ref().unwrap();
    assert_eq!((first.face, &first.look), (BotFace::Cat, &None));
    assert_eq!(to_value(&state.bots[1].bot).unwrap()["look"], look());
}

#[test]
fn add_and_set_name_the_invalid_part_of_a_look() {
    let array = json!(["bear", "metal", "#a8693f", "#ffffff", 6]);
    let malformed = json!({"bot_id":"a", "name":"Pip", "look":array});
    assert!(from_value::<BotAddParams>(malformed.clone()).is_err());
    assert!(from_value::<BotSetParams>(malformed).is_err());
    let shown = json!({"name":"Pip", "face":"chat", "look":array});
    assert_eq!(from_value::<Bot>(shown).unwrap().look, None);

    for (field, invalid) in [
        ("shape", json!("")),
        ("shape", json!("a".repeat(33))),
        ("material", json!("Metal")),
        ("body", json!("#ffffff00")),
        ("eyes", json!("#FFFFFF")),
        ("depth", json!(2)),
        ("depth", json!(9)),
        ("depth", json!(4.5)),
    ] {
        let mut params = json!({"bot_id":"a", "name":"Pip", "look":look()});
        params["look"][field] = invalid;
        for error in [
            from_value::<BotAddParams>(params.clone()).unwrap_err(),
            from_value::<BotSetParams>(params).unwrap_err(),
        ] {
            assert!(error.to_string().contains(field), "{field}: {error}");
        }
    }
}
