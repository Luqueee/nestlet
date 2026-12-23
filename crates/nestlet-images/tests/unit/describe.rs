use super::*;
use tar::EntryType;

fn scan(entry: EntryType, name: &str, target: &str) -> Result<(), OciError> {
    let mut archive = tar::Builder::new(Vec::new());
    let mut header = tar::Header::new_gnu();
    // The setters of `Header` read paths by the host's rules and refuse the ones under test.
    header.as_old_mut().name[..name.len()].copy_from_slice(name.as_bytes());
    header.as_old_mut().linkname[..target.len()].copy_from_slice(target.as_bytes());
    header.set_entry_type(entry);
    header.set_size(0);
    header.set_cksum();
    archive.append(&header, &b""[..]).unwrap();
    let archive = archive.into_inner().unwrap();
    scan_tar(
        archive.as_slice(),
        &mut 0,
        &mut 0,
        MaterializeLimits::default(),
    )
}

#[test]
fn paths_of_a_layer_follow_the_rules_of_the_guest_on_every_host() {
    // A backslash or a colon is one more letter of a name, and `/etc` is absolute.
    for (entry, name, target) in [
        (EntryType::Regular, "units/system-a\\x2db.slice", ""),
        (EntryType::Regular, "a\\..\\..\\b", ""),
        (EntryType::Regular, "C:/file", ""),
        (EntryType::Symlink, "var/run", "/run"),
        (EntryType::Symlink, "usr/bin/a", "../../b"),
        (EntryType::Symlink, "a", "..\\..\\b"),
        (EntryType::Link, "a", "b/c"),
        (EntryType::Char, "./dev/null", ""),
    ] {
        scan(entry, name, target).unwrap_or_else(|error| panic!("{name}: {error}"));
    }
    for (entry, name, target) in [
        (EntryType::Regular, "/etc/passwd", ""),
        (EntryType::Regular, "a/../../b", ""),
        (EntryType::Symlink, "usr/a", "../../b"),
        (EntryType::Link, "a", "/etc/passwd"),
        (EntryType::Link, "a", "../b"),
        (EntryType::Char, "device/null", ""),
    ] {
        assert!(scan(entry, name, target).is_err(), "{name} -> {target}");
    }
}
