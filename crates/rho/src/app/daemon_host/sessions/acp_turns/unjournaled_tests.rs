use pretty_assertions::assert_eq;

use super::{add, AttachmentEvent, AttachmentReader, ATTACHMENT_FILE_NAME};

// Covers: the prompt of a turn cut off before the agent's journal had it is
// added once, however often the session loads, also to a session with no
// journal yet, when an earlier turn had the same words, and when the turn
// before it was cut off as well.
// Owner: acp_turns/unjournaled.rs.
#[test]
fn a_saved_prompt_joins_the_journal_once() {
    let prompt = || AttachmentEvent::Prompt("continue".into());
    let answer = || AttachmentEvent::AssistantTextDelta("done".into());
    let end = || AttachmentEvent::Completed;
    let cases = [
        (vec![], true),
        (vec![prompt(), answer(), end()], true),
        (vec![prompt(), answer(), end(), prompt()], false),
        (vec![prompt(), answer(), end(), prompt(), answer()], false),
        // An earlier daemon's end left the turn before it open too.
        (
            vec![AttachmentEvent::Prompt("first".into()), answer()],
            true,
        ),
    ];
    for (before, added) in cases {
        let folder = tempfile::tempdir().unwrap();
        let journal = folder.path().join(ATTACHMENT_FILE_NAME);
        if !before.is_empty() {
            let lines = before
                .iter()
                .map(|event| serde_json::to_string(event).unwrap() + "\n");
            std::fs::write(&journal, lines.collect::<String>()).unwrap();
        }
        let mut expected = before.clone();
        if added {
            expected.push(prompt());
        }

        for _ in 0..2 {
            add(folder.path(), &prompt()).unwrap();
        }

        let read = AttachmentReader::new(journal).read_new().unwrap();
        assert_eq!(read, expected, "{before:?}");
    }
}
