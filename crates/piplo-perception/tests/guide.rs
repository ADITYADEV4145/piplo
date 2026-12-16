use piplo_perception::*;
use std::time::Instant;

const SCOPE: Scope = Scope {
    window: Window {
        pid: 45,
        process_started: 10,
        id: 7,
    },
    generation: 1,
};
const WINDOW: Rect = Rect {
    x: -450.0,
    y: 100.0,
    width: 500.0,
    height: 300.0,
};

fn row(label: &str, y: f64) -> Element {
    Element {
        role: Role::Row,
        label: label.into(),
        enabled: Some(true),
        operations: vec![],
        bounds: Rect {
            x: -430.0,
            y,
            width: 100.0,
            height: 25.0,
        },
        source: Source::Fixture,
        confidence: 1.0,
    }
}

fn snapshot(revision: u64, elements: Vec<Element>) -> Observation {
    Observation {
        scope: SCOPE,
        revision,
        sampled: Instant::now(),
        window_bounds: WINDOW,
        elements,
    }
}

#[test]
fn follows_reorder_then_removes_outline_on_rename() {
    let mut guide = Guide::new(SCOPE, "Show me the December report").unwrap();
    let first = snapshot(
        1,
        vec![row("December report", 200.0), row("November report", 230.0)],
    );
    assert_eq!(
        guide.update(&first),
        Some(Guidance::Outline(first.elements[0].bounds))
    );
    let moved = snapshot(
        2,
        vec![row("November report", 200.0), row("December report", 230.0)],
    );
    assert_eq!(
        guide.update(&moved),
        Some(Guidance::Outline(moved.elements[1].bounds))
    );
    assert_eq!(guide.update(&first), None);
    assert_eq!(
        guide.update(&snapshot(3, vec![row("Annual report", 230.0)])),
        Some(Guidance::Missing)
    );
}

#[test]
fn roles_and_window_scope_exclude_secure_fields_and_overlays_and_duplicate_rows_offer_choices() {
    let mut guide = Guide::new(SCOPE, "December report").unwrap();
    let mut secure = row("December report", 150.0);
    secure.role = Role::Secure;
    let mut transient = snapshot(100, vec![row("December report", 170.0)]);
    transient.scope.window.id += 1;
    assert_eq!(guide.update(&transient), None);
    let observation = snapshot(
        1,
        vec![
            secure,
            row("December report", 250.0),
            row("December report", 200.0),
            row("December report", 500.0),
        ],
    );
    let Some(Guidance::Choices(choices)) = guide.update(&observation) else {
        panic!("expected two choices")
    };
    assert_eq!(choices.len(), 2);
    assert_eq!(
        choices[0],
        (
            "December report — choice 1".into(),
            observation.elements[2].bounds
        )
    );
}

#[test]
fn switching_scope_drops_pending_and_late_frames() {
    let mut latest = Latest::new(SCOPE);
    assert!(latest.publish(SCOPE, 1));
    let new = Scope {
        window: Window {
            id: 8,
            ..SCOPE.window
        },
        generation: 2,
    };
    latest.reset(new);
    assert!(!latest.publish(SCOPE, 2));
    assert_eq!(latest.take(), None);
    assert!(latest.publish(new, 3));
    assert!(latest.publish(new, 4));
    assert_eq!(latest.take(), Some(4));
    assert_eq!(latest.take(), None);
}

#[test]
fn fractional_mixed_scale_and_inverted_axis_round_trip_negative_origins() {
    for (x, y) in [(1.25, 1.5), (2.0, -2.0), (1.0, -1.0)] {
        let transform = Transform {
            scale_x: x,
            scale_y: y,
            offset_x: 900.0,
            offset_y: -500.0,
        };
        let result = transform
            .inverse()
            .map(transform.map(WINDOW).unwrap())
            .unwrap();
        for (actual, expected) in [
            (result.x, WINDOW.x),
            (result.y, WINDOW.y),
            (result.width, WINDOW.width),
            (result.height, WINDOW.height),
        ] {
            assert!((actual - expected).abs() < 1e-9);
        }
    }
}
