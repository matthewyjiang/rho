use pretty_assertions::assert_eq;

use super::{response, ReadError, Response};

// Covers: glab separates headers with mixed line endings and prints error bodies
// even on failure. Neither a failure body nor its headers belong in session errors.
// Owner: GitLab CLI transport.
#[test]
fn glab_headers_and_failure_bodies_do_not_reach_the_reader() {
    let answer = |status: &str, success| {
        response(
            format!("HTTP/2.0 {status}\nX-Next-Page: 2\r\nSet-Cookie: secret\n\r\nbody")
                .into_bytes(),
            success,
        )
    };
    assert_eq!(
        answer("200 OK", /*success*/ true),
        Ok(Some(Response {
            body: b"body".to_vec(),
            next: Some(2)
        }))
    );
    assert_eq!(answer("404 Not Found", /*success*/ false), Ok(None));
    let Err(ReadError::Failed(message)) = answer("403 Forbidden", /*success*/ false) else {
        panic!("a forbidden project is not a missing merge request");
    };
    assert!(!message.contains("secret") && !message.contains("body"));
}
