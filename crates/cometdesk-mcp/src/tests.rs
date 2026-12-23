//! Unit tests for the screen comparison, key names and the tool list.

use crate::{keys, schema, screen};

const JPEG: &[u8] = include_bytes!("../../cometdesk-mock/src/snapshot.jpg");

#[test]
fn reads_size_and_brightness() {
    assert_eq!(screen::size(JPEG).unwrap(), (16, 16));
    assert_eq!(screen::luma(JPEG).unwrap().len(), 16 * 16);
    assert!(screen::size(b"not a jpeg").is_err());
}

#[test]
fn crops_at_full_resolution() {
    let whole = screen::crop(JPEG, [0.0, 0.0, 1.0, 1.0]).unwrap();
    assert_eq!((whole.0.len(), whole.1), (16 * 16 * 4, (16, 16)));
    let (part, size) = screen::crop(JPEG, [0.5, 0.25, 0.5, 0.125]).unwrap();
    assert_eq!(size, (8, 2));
    assert_eq!(part[..32], whole.0[(4 * 16 + 8) * 4..][..32]);
    // Never empty, even for less than a pixel at the edge.
    assert_eq!(
        screen::crop(JPEG, [0.99, 0.99, 0.001, 0.001]).unwrap().1,
        (1, 1)
    );
}

#[test]
fn a_blinking_cursor_is_not_a_change() {
    let before = vec![10u8; 320 * 180];
    let paint = |n: usize, v: u8| {
        let mut p = before.clone();
        p[..n].fill(v);
        p
    };
    assert!(!screen::differs(&before, &paint(12, 250)), "cursor");
    assert!(!screen::differs(&before, &paint(320 * 180, 20)), "noise");
    assert!(
        screen::differs(&before, &paint(17, 250)),
        "a short line of text"
    );
    assert!(screen::differs(&before, &before[1..]), "new resolution");
}

#[test]
fn only_known_keys() {
    assert_eq!(keys::lookup("ControlLeft"), Some("ControlLeft"));
    for bad in ["ctrl", "", "KeyA KeyB", "F13"] {
        assert_eq!(keys::lookup(bad), None, "{bad:?}");
    }
}

#[test]
fn every_tool_has_a_closed_schema() {
    assert_eq!(schema::list(false).len(), 11);
    let list = schema::list(true);
    assert_eq!(list.len(), 18);
    for t in &list {
        let s = &t["inputSchema"];
        assert_eq!(s["additionalProperties"], false);
        for r in s["required"].as_array().unwrap() {
            assert!(s["properties"].get(r.as_str().unwrap()).is_some(), "{t}");
        }
    }
}
