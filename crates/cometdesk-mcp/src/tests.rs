//! Unit tests for the screen comparison, key names and the tool list.

use crate::{keys, screen, tools};

const JPEG: &[u8] = include_bytes!("../../cometdesk-mock/src/snapshot.jpg");

#[test]
fn reads_size_and_brightness() {
    assert_eq!(screen::size(JPEG).unwrap(), (16, 16));
    assert_eq!(screen::luma(JPEG).unwrap().len(), 16 * 16);
    assert!(screen::size(b"not a jpeg").is_err());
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
    let list = tools::list();
    let list = list.as_array().unwrap();
    assert_eq!(list.len(), 9);
    for t in list {
        let s = &t["inputSchema"];
        assert_eq!(s["additionalProperties"], false);
        for r in s["required"].as_array().unwrap() {
            assert!(s["properties"].get(r.as_str().unwrap()).is_some(), "{t}");
        }
    }
}
