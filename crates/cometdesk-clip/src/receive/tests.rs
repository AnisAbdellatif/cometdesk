//! Tests of `receive.rs`: file names, staging of copied files and folders, limits.

use super::*;

#[test]
fn names_lose_paths_and_bad_characters() {
    assert_eq!(sanitize("../../etc/passwd").as_deref(), Some("passwd"));
    assert_eq!(sanitize("C:\\x\\a:b.txt").as_deref(), Some("a_b.txt"));
    for refused in [".", "..", "...", " .. ", ". ."] {
        assert_eq!(sanitize(refused), None, "{refused:?}");
    }
    assert_eq!(sanitize("dir/").as_deref(), None);
    assert_eq!(sanitize(&format!("{}x", ".".repeat(200))), None);
    assert_eq!(sanitize("nul.txt").as_deref(), Some("_nul.txt"));
    assert_eq!(sanitize("com1").as_deref(), Some("_com1"));
    assert_eq!(sanitize("com0").as_deref(), Some("com0"));
    assert_eq!(sanitize("a\nb").as_deref(), Some("a_b"));
}

#[test]
fn dotfiles_keep_their_dot() {
    assert_eq!(sanitize(".gitignore").as_deref(), Some(".gitignore"));
    assert_eq!(sanitize(" .env. ").as_deref(), Some(".env"));
    // Not a device name on Windows, unlike `nul` and `nul.txt`.
    assert_eq!(sanitize(".nul").as_deref(), Some(".nul"));
    assert_eq!(
        sanitize_path(".github/x.yml").unwrap(),
        [".github", "x.yml"].map(String::from)
    );
}

#[test]
fn relative_paths_keep_folders_but_not_escapes() {
    assert_eq!(
        sanitize_path("a/b/c.txt").unwrap(),
        ["a", "b", "c.txt"].map(String::from)
    );
    assert!(sanitize_path("a/../c.txt").is_none());
    assert!(sanitize_path("a/.../c.txt").is_none());
    assert!(sanitize_path("/etc/passwd").is_none());
    assert!(sanitize_path(&["x"; 20].join("/")).is_none());
}

#[test]
fn copied_folder_stages_as_one_item() {
    let dir = std::env::temp_dir().join(format!("cometdesk-tree-{}", std::process::id()));
    let mut rx = FileReceiver::new(dir.clone());
    for (id, name) in [(1, "pics/a.txt"), (2, "pics/sub/b.txt"), (3, "solo.txt")] {
        rx.offer(id, name, 1, Purpose::Clipboard).unwrap();
        rx.data(id, b"x").unwrap();
        rx.end(id, true).unwrap();
    }
    let paths = rx.take_staged(&[1, 2, 3]).unwrap();
    assert_eq!(paths.len(), 2);
    assert!(paths[0].ends_with("pics") && paths[0].join("sub/b.txt").is_file());
    assert!(paths[1].ends_with("solo.txt") && paths[1].is_file());
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn names_that_become_equal_are_both_kept() {
    let dir = std::env::temp_dir().join(format!("cometdesk-equal-{}", std::process::id()));
    let mut rx = FileReceiver::new(dir.clone());
    for (id, name, data) in [(1, "d/a:1.txt", b"x"), (2, "d/a?1.txt", b"y")] {
        rx.offer(id, name, 1, Purpose::Clipboard).unwrap();
        rx.data(id, data).unwrap();
        rx.end(id, true).unwrap();
    }
    let paths = rx.take_staged(&[1, 2]).unwrap();
    assert_eq!(fs::read(paths[0].join("a_1.txt")).unwrap(), b"x");
    assert_eq!(fs::read(paths[0].join("a_1 (1).txt")).unwrap(), b"y");
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn folders_of_the_same_name_are_not_mixed() {
    let dir = std::env::temp_dir().join(format!("cometdesk-same-{}", std::process::id()));
    let mut rx = FileReceiver::new(dir.clone());
    let stage = |rx: &mut FileReceiver, id, name| {
        rx.offer(id, name, 1, Purpose::Clipboard).unwrap();
        rx.data(id, b"x").unwrap();
        rx.end(id, true).unwrap();
    };
    let names = |p: &Path| {
        let mut n: Vec<_> = fs::read_dir(p)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        n.sort();
        n
    };
    stage(&mut rx, 1, "src/a.txt");
    let first = rx.take_staged(&[1]).unwrap();
    assert_eq!(names(&first[0]), ["a.txt"]);
    stage(&mut rx, 2, "src/abandoned.txt"); // its batch never completes
    stage(&mut rx, 3, "src/b.txt");
    let second = rx.take_staged(&[3]).unwrap();
    assert_eq!(names(&second[0]), ["b.txt"]);
    assert!(!first[0].exists());
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn clipboard_batches_are_bounded_and_replaced() {
    let dir = std::env::temp_dir().join(format!("cometdesk-batch-{}", std::process::id()));
    let mut rx = FileReceiver::new(dir.clone());
    rx.offer(1, "big", MAX_CLIP_FILES_BYTES, Purpose::Clipboard)
        .unwrap();
    assert!(rx.offer(2, "more", 1, Purpose::Clipboard).is_err());
    rx.cancel(1);
    let stage = |rx: &mut FileReceiver, id| {
        rx.offer(id, "a.txt", 1, Purpose::Clipboard).unwrap();
        rx.data(id, b"x").unwrap();
        rx.end(id, true).unwrap();
    };
    stage(&mut rx, 3); // never announced ready
    stage(&mut rx, 4);
    let first = rx.take_staged(&[4]).unwrap();
    assert!(first[0].is_file());
    stage(&mut rx, 5);
    let second = rx.take_staged(&[5]).unwrap();
    assert!(second[0].is_file() && !first[0].exists());
    assert!(rx.staged.is_empty());
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn cancelling_a_finished_file_frees_its_place() {
    let dir = std::env::temp_dir().join(format!("cometdesk-cancel-{}", std::process::id()));
    let mut rx = FileReceiver::new(dir.clone());
    let stage = |rx: &mut FileReceiver, id| {
        rx.offer(id, "a.txt", 1, Purpose::Clipboard).unwrap();
        rx.data(id, b"x").unwrap();
        PathBuf::from(rx.end(id, true).unwrap())
    };
    let abandoned = stage(&mut rx, 1);
    rx.cancel(1);
    assert!(!abandoned.exists() && !abandoned.parent().unwrap().exists());
    rx.offer(2, "big", MAX_CLIP_FILES_BYTES, Purpose::Clipboard)
        .unwrap();
    rx.cancel(2);

    // Once handed out, the file belongs to the clipboard.
    stage(&mut rx, 3);
    let paths = rx.take_staged(&[3]).unwrap();
    rx.cancel(3);
    assert!(paths[0].is_file());
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn existing_files_are_not_overwritten() {
    let dir = std::env::temp_dir().join(format!("cometdesk-files-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("a.txt"), "x").unwrap();
    fs::write(dir.join("a (1).txt"), "x").unwrap();
    assert_eq!(unique(&dir, "a.txt"), dir.join("a (2).txt"));
    assert_eq!(unique(&dir, "b"), dir.join("b"));
    fs::remove_dir_all(&dir).unwrap();
}

#[cfg(unix)]
#[test]
fn staging_dir_and_subdirs_have_restricted_permissions() {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("cometdesk-perm-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let mut rx = FileReceiver::new(dir.clone());
    let meta = fs::metadata(&dir).unwrap();
    assert_eq!(meta.permissions().mode() & 0o777, 0o700);

    rx.offer(1, "test.txt", 4, Purpose::Clipboard).unwrap();
    rx.data(1, b"test").unwrap();
    let path = rx.end(1, true).unwrap();
    let p = Path::new(&path);
    let parent = p.parent().unwrap();
    let parent_meta = fs::metadata(parent).unwrap();
    assert_eq!(parent_meta.permissions().mode() & 0o777, 0o700);
    let file_meta = fs::metadata(p).unwrap();
    assert_eq!(file_meta.permissions().mode() & 0o777, 0o600);

    let _ = fs::remove_dir_all(&dir);
}
