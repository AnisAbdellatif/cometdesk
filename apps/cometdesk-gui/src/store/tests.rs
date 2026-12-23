//! Tests of `store.rs`: credential blobs, and loading and saving `devices.json`.

use super::*;

#[test]
fn credentials_round_trip_and_read_legacy_password() {
    let c = Credentials {
        password: Some("pw".into()),
        clip: Some("code".into()),
    };
    assert_eq!(Credentials::parse(&c.encode()), c);
    let old = Credentials::parse(&format!(
        "{LEGACY_BLOB_PREFIX}{{\"password\":\"pw\",\"clip\":\"code\"}}"
    ));
    assert_eq!(old, c);
    let legacy = Credentials::parse("{not: json}");
    assert_eq!(legacy.password.as_deref(), Some("{not: json}"));
    assert_eq!(legacy.clip, None);
    assert_eq!(legacy.clone().or(c.clone()).password, legacy.password);
    assert_eq!(legacy.or(c.clone()).clip, c.clip);
    let other = Credentials {
        password: Some("other".into()),
        clip: None,
    };
    assert!(other.clone().or(c.clone()).covers(&other));
    assert!(!other.or(c.clone()).covers(&c));
}

fn device(host: &str) -> SavedDevice {
    SavedDevice {
        name: "Comet".into(),
        host: host.into(),
        user: "admin".into(),
        target: TargetOs::Linux,
        keymap: Some("de".into()),
        clip_direction: ClipDirection::ToTarget,
        insert_paste: cometdesk_clip::PastePref::CtrlShiftV,
        audio: false,
        audio_output: String::new(),
    }
}

fn temp_path(name: &str) -> PathBuf {
    std::env::temp_dir()
        .join(format!("cometdesk-store-{}-{name}", std::process::id()))
        .join("devices.json")
}

#[test]
fn missing_file_is_empty() {
    let s = Store::load(&temp_path("missing")).unwrap();
    assert!(s.devices.is_empty());
}

#[test]
fn save_and_reload_without_secrets() {
    let path = temp_path("roundtrip");
    let mut s = Store::load(&path).unwrap();
    s.upsert(device("10.0.0.2"));
    s.save().unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(!text.to_lowercase().contains("password"), "{text}");
    let reloaded = Store::load(&path).unwrap();
    assert_eq!(reloaded.devices, vec![device("10.0.0.2")]);
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn unreadable_file_is_kept() {
    let path = temp_path("unreadable");
    let dir = path.parent().unwrap();
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(&path, "{\"devices\": [{\"target\": \"from-the-future\"}]}").unwrap();
    let (mut s, error) = Store::load_or_set_aside(&path);
    assert!(s.devices.is_empty() && error.is_some());
    s.upsert(device("10.0.0.2"));
    s.save().unwrap();
    assert_eq!(Store::load(&path).unwrap().devices.len(), 1);
    let kept = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| *p != path)
        .expect("the old file is still there");
    let text = std::fs::read_to_string(kept).unwrap();
    assert!(text.contains("from-the-future"));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn upsert_replaces_same_host_and_user() {
    let mut s = Store {
        path: None,
        devices: vec![],
    };
    s.upsert(device("a"));
    let mut renamed = device("a");
    renamed.name = "Office".into();
    s.upsert(renamed);
    s.upsert(device("b"));
    assert_eq!(s.devices.len(), 2);
    assert_eq!(s.devices[0].name, "Office");
    assert_eq!(s.remove(5), None);
    assert_eq!(s.remove(0).unwrap().host, "a");
}

#[test]
fn unknown_fields_and_defaults() {
    let f: File = serde_json::from_str(r#"{"devices":[{"host":"h","extra":1}],"v":2}"#).unwrap();
    assert_eq!(f.devices[0].target, TargetOs::Windows);
    assert_eq!(f.devices[0].display_name(), "h");
}

#[test]
fn target_os_key_options() {
    assert!(TargetOs::Windows.key_options(false).swap_cmd_ctrl);
    assert!(TargetOs::Linux.key_options(false).swap_cmd_ctrl);
    assert!(!TargetOs::MacOs.key_options(false).swap_cmd_ctrl);
    assert!(!TargetOs::Bios.key_options(true).swap_cmd_ctrl);
    assert!(TargetOs::Bios.key_options(true).iso_fix);
}
