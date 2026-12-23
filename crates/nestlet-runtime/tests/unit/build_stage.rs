use super::*;

#[test]
fn summary_reads_the_success_line() {
    assert_eq!(summary("x\nNESTLET-BUILD cached=2 total=5\n"), Some((2, 5)));
    assert_eq!(summary("NESTLET-BUILD cached=x total=5"), None);
    assert_eq!(summary("nothing"), None);
}

#[cfg(target_os = "linux")]
#[test]
fn image_round_trips_a_file() {
    let dir = std::env::temp_dir().join(format!("nestlet-stage-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(dir.join("src/image.tar"), b"payload").unwrap();
    image_of(&dir.join("src"), &dir.join("a.img")).unwrap();
    extract(&dir.join("a.img"), "image.tar", &dir.join("out")).unwrap();
    assert_eq!(fs::read(dir.join("out")).unwrap(), b"payload");
    assert!(extract(&dir.join("a.img"), "absent", &dir.join("none")).is_err());
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_cache_has_one_user_at_a_time_across_hosts() {
    let dir = tempfile::tempdir().unwrap();
    let first = try_lock_cache(dir.path()).unwrap().expect("free");
    // Another host opens the same file by name and finds it taken.
    assert!(try_lock_cache(dir.path()).unwrap().is_none());
    drop(first);
    assert!(try_lock_cache(dir.path()).unwrap().is_some());
}
