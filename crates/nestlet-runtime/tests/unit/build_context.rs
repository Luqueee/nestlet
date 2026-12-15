use super::*;
use std::io::Read;

/// What an SDK streams: an entry and, for a file, its bytes.
struct Item(Entry, Vec<u8>);

fn file(path: &str, mode: u32, bytes: &str) -> Item {
    Item(
        Entry {
            path: path.into(),
            kind: Kind::File,
            mode,
            size: bytes.len() as u64,
            link: String::new(),
        },
        bytes.as_bytes().to_vec(),
    )
}

fn dir(path: &str) -> Item {
    Item(
        Entry {
            path: path.into(),
            kind: Kind::Directory,
            mode: 0o755,
            size: 0,
            link: String::new(),
        },
        Vec::new(),
    )
}

fn link(path: &str, target: &str) -> Item {
    Item(
        Entry {
            path: path.into(),
            kind: Kind::Symlink,
            mode: 0o777,
            size: 0,
            link: target.into(),
        },
        Vec::new(),
    )
}

fn patterns(lines: &[&str]) -> Vec<String> {
    lines.iter().map(|line| (*line).to_owned()).collect()
}

const BIG: u64 = 1 << 30;

fn pack(
    ignore: &[&str],
    limit: u64,
    sources: &[&str],
    items: Vec<Item>,
) -> Result<Vec<u8>, ContextError> {
    let mut writer = ContextWriter::new(Vec::new(), &patterns(ignore), limit, sources);
    for Item(entry, bytes) in items {
        writer.entry(entry)?;
        // A file arrives in more than one part.
        for part in bytes.chunks(3) {
            writer.data(part)?;
        }
    }
    writer.finish()
}

/// `(kind and name, mode, link, bytes)` of every member, checking owner, mtime and checksum.
fn listing(archive: &[u8]) -> Vec<(String, u32, String, String)> {
    assert_eq!(archive.len() % 512, 0);
    let mut out = Vec::new();
    for member in tar::Archive::new(archive).entries().unwrap() {
        let mut member = member.unwrap();
        let header = member.header().clone();
        assert_eq!((header.uid().unwrap(), header.gid().unwrap()), (0, 0));
        assert_eq!(header.mtime().unwrap(), 0);
        let kind = match header.entry_type() {
            tar::EntryType::Regular => '-',
            tar::EntryType::Directory => 'd',
            tar::EntryType::Symlink => 'l',
            other => panic!("{other:?}"),
        };
        let name = member.path().unwrap().to_string_lossy().into_owned();
        let link = member
            .link_name()
            .unwrap()
            .map(|l| l.to_string_lossy().into_owned())
            .unwrap_or_default();
        let mut data = String::new();
        member.read_to_string(&mut data).unwrap();
        out.push((format!("{kind} {name}"), header.mode().unwrap(), link, data));
    }
    out
}

fn names(archive: &[u8]) -> Vec<String> {
    listing(archive)
        .into_iter()
        .map(|(name, ..)| name)
        .collect()
}

fn invalid(result: Result<Vec<u8>, ContextError>) -> (String, String) {
    match result {
        Err(ContextError::Invalid { path, message }) => (path, message),
        other => panic!("expected a refused context, got {:?}", other.map(|_| ())),
    }
}

/// The context the SDK tests used: its `.dockerignore` lines come first, then the caller's.
fn fixture() -> Vec<Item> {
    vec![
        file(
            ".dockerignore",
            0o644,
            "*.log\n!keep.log\nnode_modules/\n# comment\n\n/only-root.txt\n",
        ),
        file("a.sh", 0o755, "#!/bin/sh\n"),
        dir("data"),
        file("data/b.txt", 0o640, "B"),
        file("drop.log", 0o644, "d"),
        dir("deep"),
        dir("deep/a"),
        dir("deep/a/b"),
        dir("deep/a/b/cache"),
        file("deep/a/b/cache/x", 0o644, "x"),
        file("deep/a/b/other", 0o644, "o"),
        file("deep/cache", 0o644, "c"),
        file("keep.log", 0o644, "k"),
        link("link", "../outside.txt"),
        dir("node_modules"),
        file("node_modules/x.js", 0o644, "x"),
        file("only-root.txt", 0o644, "r"),
        dir("sub"),
        file("sub/only-root.txt", 0o644, "s"),
        file("sub/skip.tmp", 0o644, "t"),
        link("updir", "/tmp/somewhere"),
    ]
}

const FIXTURE_IGNORE: &[&str] = &[
    "*.log",
    "!keep.log",
    "node_modules/",
    "# comment",
    "",
    "/only-root.txt",
    "*.tmp",
    "deep/**/cache",
];

#[test]
fn the_archive_holds_regular_files_directories_and_links_with_stable_metadata() {
    let archive = pack(FIXTURE_IGNORE, BIG, &[], fixture()).unwrap();
    let members = listing(&archive);
    let names: Vec<(&str, u32)> = members
        .iter()
        .map(|(name, mode, ..)| (name.as_str(), *mode))
        .collect();
    assert_eq!(
        names,
        [
            ("- .dockerignore", 0o644),
            ("- a.sh", 0o755),
            ("d data/", 0o755),
            ("- data/b.txt", 0o640),
            ("d deep/", 0o755),
            ("d deep/a/", 0o755),
            ("d deep/a/b/", 0o755),
            ("- deep/a/b/other", 0o644),
            ("- keep.log", 0o644),
            ("l link", 0o777),
            ("d sub/", 0o755),
            ("- sub/only-root.txt", 0o644),
            ("l updir", 0o777),
        ]
    );
    let by_name = |name: &str| members.iter().find(|m| m.0 == name).unwrap();
    assert_eq!(by_name("- a.sh").3, "#!/bin/sh\n");
    assert_eq!(by_name("l link").2, "../outside.txt");
    assert_eq!(by_name("l updir").2, "/tmp/somewhere");
    assert_eq!(
        pack(FIXTURE_IGNORE, BIG, &[], fixture()).unwrap(),
        archive,
        "equal contexts give equal archives"
    );
    // Without anything, the archive is its end marker.
    assert_eq!(pack(&[], BIG, &[], vec![]).unwrap(), vec![0u8; 1024]);
}

#[test]
fn a_link_is_stored_as_a_link_whatever_it_points_at() {
    let archive = pack(&[], BIG, &[], vec![link("l", "/etc/passwd")]).unwrap();
    assert_eq!(
        listing(&archive),
        [(
            "l l".to_owned(),
            0o777,
            "/etc/passwd".to_owned(),
            String::new()
        )]
    );
    // The host stores 0o777 for a link whatever mode it was sent.
    let mut odd = link("l", "x");
    odd.0.mode = 0o4755;
    assert_eq!(
        listing(&pack(&[], BIG, &[], vec![odd]).unwrap())[0].1,
        0o777
    );
}

#[test]
fn long_paths_use_the_ustar_prefix_and_paths_that_cannot_fit_are_refused() {
    let first = "d".repeat(60);
    let second = format!("{first}/{}", "e".repeat(60));
    let long = format!("{second}/file.txt");
    let archive = pack(
        &[],
        BIG,
        &[],
        vec![dir(&first), dir(&second), file(&long, 0o644, "x")],
    )
    .unwrap();
    assert_eq!(
        names(&archive),
        [
            format!("d {first}/"),
            format!("d {second}/"),
            format!("- {long}")
        ]
    );

    let wide = "x".repeat(100);
    let deep = format!("{wide}/{}", "y".repeat(100));
    let (path, message) = invalid(pack(&[], BIG, &[], vec![dir(&wide), dir(&deep)]));
    assert_eq!(path, deep);
    assert!(message.contains("too long"), "{message}");
    let (path, _) = invalid(pack(&[], BIG, &[], vec![link("l", &"t".repeat(101))]));
    assert_eq!(path, "l", "the entry is named, never what it points at");
}

#[test]
fn an_entry_outside_the_context_refuses_it_naming_only_the_path() {
    for bad in [
        "/etc/passwd",
        "../x",
        "a/../b",
        "..",
        "./a",
        "a/.",
        "a//b",
        "a/",
        "",
        "a\0b",
    ] {
        let (path, _) = invalid(pack(&[], BIG, &[], vec![file(bad, 0o644, "x")]));
        assert_eq!(path, bad);
    }
    // Excluded entries are checked too: a pattern must not hide a path that leaves the context.
    let (path, _) = invalid(pack(&["*"], BIG, &[], vec![file("../x", 0o644, "x")]));
    assert_eq!(path, "../x");
}

#[test]
fn nothing_is_stored_through_a_link_or_a_missing_directory() {
    let through = pack(
        &[],
        BIG,
        &[],
        vec![link("l", "/etc"), file("l/passwd", 0o644, "x")],
    );
    assert_eq!(invalid(through).0, "l/passwd");
    let missing = pack(&[], BIG, &[], vec![file("a/b", 0o644, "x")]);
    assert_eq!(invalid(missing).0, "a/b");
    let under_file = pack(
        &[],
        BIG,
        &[],
        vec![file("f", 0o644, ""), file("f/x", 0o644, "")],
    );
    assert_eq!(invalid(under_file).0, "f/x");
    let twice = pack(&[], BIG, &[], vec![dir("a"), dir("a")]);
    assert_eq!(invalid(twice).0, "a");
}

#[test]
fn an_entry_that_is_not_what_it_says_is_refused() {
    let mut mode = file("f", 0o644, "");
    mode.0.mode = 0o10000;
    assert_eq!(invalid(pack(&[], BIG, &[], vec![mode])).0, "f");
    let mut sized = dir("d");
    sized.0.size = 1;
    assert_eq!(invalid(pack(&[], BIG, &[], vec![sized])).0, "d");
    let mut target = file("f", 0o644, "");
    target.0.link = "x".into();
    assert_eq!(invalid(pack(&[], BIG, &[], vec![target])).0, "f");
    assert_eq!(invalid(pack(&[], BIG, &[], vec![link("l", "")])).0, "l");
    let mut huge = file("f", 0o644, "");
    huge.0.size = 1 << 40;
    // The limit speaks first; with room, the format cannot hold the size.
    let mut writer = ContextWriter::new(Vec::new(), &[], u64::MAX, &[]);
    assert!(matches!(
        writer.entry(huge.0),
        Err(ContextError::Invalid { .. })
    ));
}

#[test]
fn a_directory_that_is_excluded_takes_everything_below_it() {
    let items = vec![
        dir("node_modules"),
        file("node_modules/keep", 0o644, "k"),
        // Its directory entry may be missing: it is excluded all the same.
        file("build/out", 0o644, "o"),
        file("ok", 0o644, "ok"),
    ];
    let archive = pack(
        &["node_modules/", "!node_modules/keep", "build/"],
        BIG,
        &[],
        items,
    )
    .unwrap();
    assert_eq!(names(&archive), ["- ok"]);
}

#[test]
fn excluded_entries_do_not_count_against_the_limit() {
    let items = || {
        vec![
            file("big.log", 0o644, &"x".repeat(5000)),
            file("a", 0o644, "12345"),
        ]
    };
    // One header, one padded data block, the end marker.
    let fits = 512 + 512 + 1024;
    pack(&["*.log"], fits, &[], items()).unwrap();
    assert!(matches!(
        pack(&["*.log"], fits - 1, &[], items()),
        Err(ContextError::TooLarge)
    ));
    assert!(matches!(
        pack(&[], 4096, &[], items()),
        Err(ContextError::TooLarge)
    ));
}

#[test]
fn the_framing_of_the_stream_is_checked() {
    let malformed = |result: Result<Vec<u8>, ContextError>| {
        assert!(
            matches!(result, Err(ContextError::Malformed(_))),
            "{:?}",
            result.map(|_| ())
        );
    };
    let mut w = ContextWriter::new(Vec::new(), &[], BIG, &[]);
    assert!(
        matches!(w.data(b"x"), Err(ContextError::Malformed(_))),
        "data without a file"
    );
    w.entry(file("f", 0o644, "abc").0).unwrap();
    assert!(
        matches!(
            w.entry(file("g", 0o644, "").0),
            Err(ContextError::Malformed(_))
        ),
        "an entry before the file ended"
    );
    let mut w = ContextWriter::new(Vec::new(), &[], BIG, &[]);
    w.entry(file("f", 0o644, "abc").0).unwrap();
    w.data(b"ab").unwrap();
    assert!(
        matches!(w.data(b"cd"), Err(ContextError::Malformed(_))),
        "more than the size"
    );
    let mut w = ContextWriter::new(Vec::new(), &[], BIG, &[]);
    w.entry(file("f", 0o644, "abc").0).unwrap();
    w.data(b"ab").unwrap();
    malformed(w.finish());
    // The same for a file that is excluded.
    let mut w = ContextWriter::new(Vec::new(), &patterns(&["f"]), BIG, &[]);
    w.entry(file("f", 0o644, "abc").0).unwrap();
    assert!(matches!(w.data(b"abcd"), Err(ContextError::Malformed(_))));
    let mut w = ContextWriter::new(Vec::new(), &patterns(&["f"]), BIG, &[]);
    w.entry(file("f", 0o644, "abc").0).unwrap();
    w.data(b"abc").unwrap();
    names(&w.finish().unwrap());
}

/// The context of the SDK's copy test: files, a directory, links, an ignored file.
fn copy_fixture() -> Vec<Item> {
    vec![
        file(".dockerignore", 0o644, "*.log\n"),
        dir("real"),
        file("real/f", 0o644, "x"),
        file("skipped.log", 0o644, "x"),
        link("up", "/tmp"),
        link("viaLink", "real"),
    ]
}

#[test]
fn a_copy_needs_files_that_exist_are_not_links_and_are_not_excluded() {
    let ok =
        |ignore: &[&str], source: &str| pack(ignore, BIG, &[source], copy_fixture()).map(|_| ());
    for (source, why) in [
        ("missing", "does not exist"),
        ("skipped.log", "is excluded"),
        ("viaLink/f", "must not pass through"),
        ("up/secret", "must not pass through"),
        ("real/f/more", "must not pass through"),
        ("real/missing", "does not exist"),
    ] {
        let (path, message) = invalid(pack(&["*.log"], BIG, &[source], copy_fixture()));
        assert_eq!(path, source);
        assert!(message.contains(why), "{source}: {message}");
    }
    let (_, message) = invalid(pack(&["real/"], BIG, &["real"], copy_fixture()));
    assert!(message.contains("is excluded"), "{message}");
    // A link at the last component is stored as a link, so it may be named.
    for source in ["viaLink", ".", "real", "real/f", "./real//f"] {
        ok(&["*.log"], source).unwrap();
    }
    // A pattern that excludes a directory excludes it for a copy too, even from below it.
    assert!(ok(&["real/"], "real/f").is_err());
}

#[test]
fn a_copy_source_is_checked_after_the_whole_context_is_known() {
    // The source is named first and the file arrives later; both orders pass.
    let mut items = copy_fixture();
    items.reverse();
    // Reversed, the directory comes after its file: that is its own refusal, not the copy's.
    assert_eq!(invalid(pack(&[], BIG, &["real/f"], items)).0, "real/f");
    pack(&[], BIG, &["real/f"], copy_fixture()).unwrap();
}
