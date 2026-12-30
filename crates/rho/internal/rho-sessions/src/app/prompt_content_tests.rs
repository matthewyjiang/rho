use pretty_assertions::assert_eq;
use rho_protocol::ContentBlock;
use rho_sdk::model::{self, ImageContent};

use super::{steer_input, InvalidPrompt, Prompt};

/// A 1x1 PNG.
const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";
/// `<svg xmlns="http://www.w3.org/2000/svg"/>`.
const SVG: &str = "PHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciLz4=";

fn resource_link(uri: &str, description: Option<&str>) -> ContentBlock {
    ContentBlock::ResourceLink {
        uri: uri.into(),
        name: "notes".into(),
        description: description.map(str::to_owned),
    }
}

// Covers: each prompt block reaches the model as typed text or image, or as
// fenced context: a resource as its text, a resource link as its
// description, else its name, and a block rho cannot read as a marker.
// Owner: prompt content conversion (daemon and ACP prompts).
#[test]
fn prompt_blocks_reach_the_model_as_text_images_or_fenced_context() {
    let prompt = [
        ContentBlock::Text {
            text: "hello".into(),
        },
        ContentBlock::Image {
            mime_type: "image/png".into(),
            data: PNG.into(),
        },
        ContentBlock::Resource {
            uri: "file:///workspace/main.rs".into(),
            text: "fn main() {}".into(),
        },
        resource_link("file:///workspace/notes.md", None),
        resource_link("file:///workspace/plan.md", Some("the plan")),
        ContentBlock::Unknown,
    ];

    let input = Prompt::parse(&prompt).unwrap().person;

    assert_eq!(
        input.blocks(),
        [
            model::ContentBlock::Text("hello".into()),
            model::ContentBlock::Image(ImageContent {
                data: PNG.into(),
                mime_type: "image/png".into(),
            }),
            model::ContentBlock::Text(
                "```resource file:///workspace/main.rs\nfn main() {}\n```".into()
            ),
            model::ContentBlock::Text("```resource file:///workspace/notes.md\nnotes\n```".into()),
            model::ContentBlock::Text(
                "```resource file:///workspace/plan.md\nthe plan\n```".into()
            ),
            model::ContentBlock::Text("```context unsupported\n\n```".into()),
        ]
    );
}

// Covers: an image whose data is not base64, not a PNG, JPEG, GIF, or WebP
// (an SVG), or not the type it declares is refused, naming the block, before
// a turn starts; one that checks out reaches the model.
// Owner: prompt content conversion (daemon and ACP prompts).
#[test]
fn prompt_images_must_be_the_image_they_declare() {
    let cases = [
        (
            "not base64",
            "image/png",
            "not base64!",
            Err(InvalidPrompt::ImageNotBase64 { index: 1 }),
        ),
        (
            "an svg",
            "image/svg+xml",
            SVG,
            Err(InvalidPrompt::ImageUnrecognized { index: 1 }),
        ),
        (
            "a png declared jpeg",
            "image/jpeg",
            PNG,
            Err(InvalidPrompt::ImageMismatch {
                index: 1,
                declared: "image/jpeg".into(),
                actual: "image/png",
            }),
        ),
        (
            "a png",
            "image/png",
            PNG,
            Ok(vec![
                model::ContentBlock::Text("look".into()),
                model::ContentBlock::Image(ImageContent {
                    data: PNG.into(),
                    mime_type: "image/png".into(),
                }),
            ]),
        ),
    ];
    for (name, mime_type, data, expected) in cases {
        let prompt = [
            ContentBlock::Text {
                text: "look".into(),
            },
            ContentBlock::Image {
                mime_type: mime_type.into(),
                data: data.into(),
            },
        ];
        assert_eq!(
            Prompt::parse(&prompt).map(|input| input.person.blocks().to_vec()),
            expected,
            "{name}"
        );
    }
}

// Covers: a resource body or URI that holds its own fence cannot close the
// generated fence early.
// Owner: prompt content conversion.
#[test]
fn fenced_context_outgrows_backticks_in_the_body_and_header() {
    for (block, expected) in [
        (
            ContentBlock::Resource {
                uri: "file:///workspace/readme.md".into(),
                text: "```rust\nfn main() {}\n```".into(),
            },
            "````resource file:///workspace/readme.md\n```rust\nfn main() {}\n```\n````",
        ),
        (
            resource_link("file:///workspace/notes.md\n```\ninjected", None),
            "````resource file:///workspace/notes.md\n```\ninjected\nnotes\n````",
        ),
    ] {
        let input = Prompt::parse(&[block]).unwrap().person;
        assert_eq!(input.blocks(), [model::ContentBlock::Text(expected.into())]);
    }
}

// Covers: context blocks never join the person's message, which a prompt of
// nothing but context lacks, so it is refused before a turn starts
// Owner: prompt content conversion (daemon and ACP prompts).
#[test]
fn context_stays_out_of_the_person_message() {
    let context = || ContentBlock::Context {
        text: "<host_rules>be brief</host_rules>".into(),
    };
    let typed = ContentBlock::Text {
        text: "hello".into(),
    };
    let cases = [
        (
            "context and a message",
            vec![context(), typed],
            Ok(vec![model::ContentBlock::Text("hello".into())]),
        ),
        ("only context", vec![context()], Err(InvalidPrompt::Empty)),
    ];
    for (name, prompt, expected) in cases {
        assert_eq!(
            Prompt::parse(&prompt).map(|prompt| prompt.person.blocks().to_vec()),
            expected,
            "{name}"
        );
    }
}
// Covers: a steer's attachments follow its text, an image-only steer is the
// attachments alone, and an attachment a steer does not take, or an image a
// prompt would refuse, is refused naming the attachment by its position.
// Owner: prompt content conversion (daemon steers).
#[test]
fn steer_attachments_follow_the_text_and_are_checked_as_a_prompts() {
    let png = || ContentBlock::Image {
        mime_type: "image/png".into(),
        data: PNG.into(),
    };
    let model_png = || {
        model::ContentBlock::Image(ImageContent {
            data: PNG.into(),
            mime_type: "image/png".into(),
        })
    };
    let cases = [
        (
            "text and attachments",
            "look",
            vec![png(), resource_link("file:///workspace/notes.md", None)],
            Ok(vec![
                model::ContentBlock::Text("look".into()),
                model_png(),
                model::ContentBlock::Text(
                    "```resource file:///workspace/notes.md\nnotes\n```".into(),
                ),
            ]),
        ),
        ("an image alone", "", vec![png()], Ok(vec![model_png()])),
        (
            "text in the attachments",
            "look",
            vec![
                png(),
                ContentBlock::Text {
                    text: "more".into(),
                },
            ],
            Err(InvalidPrompt::NotAnAttachment { index: 1 }),
        ),
        (
            "context in the attachments",
            "look",
            vec![ContentBlock::Context {
                text: "rules".into(),
            }],
            Err(InvalidPrompt::NotAnAttachment { index: 0 }),
        ),
        (
            "an svg",
            "look",
            vec![ContentBlock::Image {
                mime_type: "image/svg+xml".into(),
                data: SVG.into(),
            }],
            Err(InvalidPrompt::ImageUnrecognized { index: 0 }),
        ),
    ];
    for (name, text, attachments, expected) in cases {
        assert_eq!(
            steer_input(text.into(), &attachments).map(|input| input.blocks().to_vec()),
            expected,
            "{name}"
        );
    }
}
