use pretty_assertions::assert_eq;

use super::{verdict, Answer, Verdict};

// Covers: what each APNs answer means: delivered, a dead device token to
// drop, an expired provider token to renew, what may pass to retry, and
// what will not change by asking again.
// Owner: push sender.
#[test]
fn each_apns_answer_has_its_verdict() {
    let status = |code: u16, reason: Option<&str>| Answer::Status(code, reason.map(str::to_owned));
    let cases = [
        (status(200, None), Verdict::Delivered),
        (status(410, Some("Unregistered")), Verdict::Unregistered),
        (status(400, Some("BadDeviceToken")), Verdict::Unregistered),
        (status(400, Some("BadCollapseId")), Verdict::Stop),
        (status(403, Some("ExpiredProviderToken")), Verdict::NewToken),
        (status(403, Some("InvalidProviderToken")), Verdict::Stop),
        (status(413, Some("PayloadTooLarge")), Verdict::Stop),
        (status(429, Some("TooManyRequests")), Verdict::Retry),
        (status(500, None), Verdict::Retry),
        (status(503, Some("ServiceUnavailable")), Verdict::Retry),
        (Answer::Error("connection reset".to_owned()), Verdict::Retry),
        (
            Answer::Local("invalid header value".to_owned()),
            Verdict::Stop,
        ),
    ];
    for (answer, expected) in cases {
        assert_eq!(verdict(&answer), expected, "{answer}");
    }
}
