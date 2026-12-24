use super::super::reports::report;
use super::{Account, Audience, Problem, Reading};
use pretty_assertions::assert_eq;
use rho_protocol::{LimitsProxyProvider, LimitsSection, LimitsSectionId};

// Covers: sharing a refresh cannot reveal local diagnostics or free-form labels to a device.
// Owner: the monitor's audience projection, independent of refresh leadership.
#[test]
fn mixed_inventory_keeps_local_labels_and_skips_private() {
    use super::super::reports::{Kind, Report};
    use rho_protocol::{LimitsProxyKind, LimitsProxyWindow};
    use std::num::{NonZeroU8, NonZeroUsize};

    let body=br#"{"groups":[
        {"displayName":"API allowance","buckets":[{"remainingFraction":0.99}]},
        {"displayName":"API allowance","buckets":[{"window":"5h"},{"window":"week"},{"window":"week"}]},
        {"displayName":"private","buckets":[{"description":"Vibe Code allowance","remainingFraction":1},{"window":"weekly private","remainingFraction":1}]}
    ]}"#;
    let mut reading = Reading::new();
    reading.skipped.unsupported = 4;
    reading.accounts.push(Account {
        number: 1,
        provider: Some(LimitsProxyProvider::Mistral),
        report: report(1, body),
    });
    reading.accounts.push(Account {
        number: 2,
        provider: Some(LimitsProxyProvider::Claude),
        report: Err(Problem::Plugin),
    });
    reading.accounts.push(Account {
        number: 3,
        provider: Some(LimitsProxyProvider::Claude),
        report: report(3, b"{}"),
    });
    let mut usage = Report::default();
    usage.push(4, Kind::FiveHour, Some(25.0), None);
    usage.push(4, Kind::Weekly, Some(0.0), None);
    usage.windows[1].estimated_weight = NonZeroU8::new(5);
    reading.accounts.push(Account {
        number: 4,
        provider: Some(LimitsProxyProvider::Codex),
        report: Ok(usage),
    });
    let project = |audience| {
        let mut row = LimitsSection::new(LimitsSectionId::new("test".into()), "test".into());
        reading.publish(&mut row, audience, rho_protocol::LimitsOrigin::Live);
        let sample = row.sample.unwrap();
        assert!(sample.partial);
        assert!(!serde_json::to_string(&sample).unwrap().contains("private"));
        sample.windows
    };
    let local = project(Audience::Local);
    assert_eq!(
        local.iter().map(|w| w.label.as_str()).collect::<Vec<_>>(),
        [
            "Monitor",
            "Mistral 1 / API allowance",
            "Mistral 1 / 5-hour",
            "Mistral 1 / Weekly",
            "Mistral 1 / Weekly (4)",
            "Mistral 1 / Vibe Code allowance",
            "Mistral 1 / Window 6",
            "Claude 2",
            "Claude 3",
            "Codex 4 / 5-hour",
            "Codex 4 / Weekly"
        ]
    );
    assert!(local[0].note.as_deref().unwrap().starts_with("4 skipped"));
    let device = project(Audience::Device);
    assert!(device.iter().all(|w| w.proxy.is_none()));
    assert!(local[0].proxy.is_none());
    assert!(local[1..9].iter().all(|w| w
        .proxy
        .is_some_and(|p| p.kind.is_none() && p.estimated_weight.is_none())));
    let mut codex =
        LimitsProxyWindow::new(LimitsProxyProvider::Codex, NonZeroUsize::new(4).unwrap());
    codex.kind = Some(LimitsProxyKind::FiveHour);
    assert_eq!(local[9].proxy, Some(codex));
    codex.kind = Some(LimitsProxyKind::Weekly);
    codex.estimated_weight = NonZeroU8::new(5);
    assert_eq!(local[10].proxy, Some(codex));
    assert_eq!(
        device.iter().map(|w| w.label.as_str()).collect::<Vec<_>>(),
        [
            "Monitor",
            "Account 1 / Window 1",
            "Account 1 / Window 2",
            "Account 1 / Window 3",
            "Account 1 / Window 4",
            "Account 1 / Window 5",
            "Account 1 / Window 6",
            "Account 2",
            "Account 3",
            "Account 4 / Window 1",
            "Account 4 / Window 2"
        ]
    );
    assert_eq!(
        device[0].note.as_deref(),
        Some("unsupported or ambiguous accounts")
    );
    assert_eq!(device[7].note.as_deref(), Some("unavailable"));
    assert_eq!(device[8].note.as_deref(), Some("no windows reported"));
}

// Covers: expanded local names must not turn the only retained meter into a size notice.
// Owner: monitor projection after the anonymous-window budget check.
#[test]
fn local_labels_yield_to_the_measurement() {
    let buckets = "{},".repeat(16_999);
    let body = format!(
        r#"{{"groups":[{{"displayName":"Vibe Code allowance","buckets":[{buckets}{{"remainingFraction":0}}]}}]}}"#
    );
    let mut reading = Reading::new();
    reading.accounts.push(Account {
        number: 1,
        provider: Some(LimitsProxyProvider::Mistral),
        report: report(1, body.as_bytes()),
    });
    reading.accounts.push(Account {
        number: 2,
        provider: None,
        report: Err(Problem::Plugin),
    });
    assert!(body.len() < super::super::QUOTA_BYTES);
    assert!(reading.accounts[0]
        .bytes()
        .is_ok_and(|n| n <= super::WINDOW_BYTES));
    let mut row = LimitsSection::new(LimitsSectionId::new("test".into()), "test".into());
    reading.publish(
        &mut row,
        Audience::Local,
        rho_protocol::LimitsOrigin::Cached,
    );
    let sample = row.sample.as_ref().unwrap();
    assert!(sample.partial);
    assert_eq!(sample.windows[16_999].remaining_percent, Some(0.0));
    assert!(sample.windows.iter().all(|w| w.proxy.is_none()));
    assert_eq!(
        sample.windows[17_000].note,
        Some(Problem::Plugin.note(Audience::Local))
    );
    assert!(sample.windows[17_001].note.is_some());

    // This smaller projection fits with labels but not with every optional hint.
    if let Ok(report) = &mut reading.accounts[0].report {
        report.windows.drain(..6_000);
    }
    reading.publish(&mut row, Audience::Local, rho_protocol::LimitsOrigin::Live);
    let sample = row.sample.unwrap();
    assert_eq!(sample.windows.len(), 11_001);
    assert!(sample.windows.iter().all(|w| w.proxy.is_none()));
    assert_eq!(sample.windows[0].label, "Mistral 1 / Vibe Code allowance");
}
