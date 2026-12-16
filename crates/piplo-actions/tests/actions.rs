use piplo_actions::*;
use piplo_perception::{Scope, Window};
use std::time::Instant;

fn snapshot() -> Snapshot {
    Snapshot {
        scope: Scope {
            window: Window {
                pid: 23,
                process_started: 2,
                id: 3,
            },
            generation: 1,
        },
        revision: 1,
        sampled: Instant::now(),
        focused: true,
        authorized: true,
        filter_enabled: true,
        user_epoch: 0,
        filter: Filter::December,
        opened: None,
        controls: ReportControls::default(),
        rows: vec![
            Row {
                document: DocumentId(12),
                december: true,
                draft_rank: Some(12),
                enabled: true,
            },
            Row {
                document: DocumentId(11),
                december: true,
                draft_rank: Some(8),
                enabled: true,
            },
            Row {
                document: DocumentId(20),
                december: false,
                draft_rank: Some(20),
                enabled: true,
            },
            Row {
                document: DocumentId(30),
                december: true,
                draft_rank: None,
                enabled: true,
            },
        ],
    }
}

#[test]
fn resolves_identity_not_order_and_treats_duplicate_rank_as_ambiguous() {
    let mut snapshot = snapshot();
    snapshot.rows.rotate_left(1);
    assert_eq!(snapshot.latest_draft(), Ok(DocumentId(12)));
    snapshot.rows[0].draft_rank = Some(12);
    assert_eq!(snapshot.latest_draft(), Err(SelectionError::Ambiguous));
}

#[test]
fn rejects_disabled_latest_row_and_duplicate_ids() {
    let mut snapshot = snapshot();
    snapshot.rows[0].enabled = false;
    assert_eq!(snapshot.latest_draft(), Err(SelectionError::Disabled));
    snapshot.rows[1].document = snapshot.rows[0].document;
    assert_eq!(snapshot.latest_draft(), Err(SelectionError::Ambiguous));
}

#[test]
fn parser_has_no_unknown_or_string_executable_action() {
    assert!(is_fixture_request(
        "Filter reports to December and open the latest draft."
    ));
    for rejected in [
        "Send the report",
        "Pay invoice",
        "Delete the report",
        "Change permissions",
        "Enter password",
        "Filter reports to December and open the latest draft; sh",
    ] {
        assert!(!is_fixture_request(rejected));
    }
}
