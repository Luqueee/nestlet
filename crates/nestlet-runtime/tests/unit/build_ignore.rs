use super::*;

/// `(patterns, path, is a directory, excluded)`; the cases the SDKs' own ignore rules pinned.
const CASES: &[(&[&str], &str, bool, bool)] = &[
    // The last matching pattern decides; negation re-includes.
    (&["*.log", "!keep.log"], "drop.log", false, true),
    (&["*.log", "!keep.log"], "keep.log", false, false),
    (&["!keep.log", "*.log"], "keep.log", false, true),
    // Without a slash a pattern matches at any depth; with one it is anchored.
    (&["*.tmp"], "sub/skip.tmp", false, true),
    (&["*.tmp"], "skip.tmp", false, true),
    (&["sub/*.tmp"], "sub/skip.tmp", false, true),
    (&["sub/*.tmp"], "deep/sub/skip.tmp", false, false),
    (&["/only-root.txt"], "only-root.txt", false, true),
    (&["/only-root.txt"], "sub/only-root.txt", false, false),
    (&["only-root.txt"], "sub/only-root.txt", false, true),
    // `*` and `?` stop at a slash.
    (&["a*"], "a/b", false, false),
    (&["a*/b"], "ax/b", false, true),
    (&["a*/b"], "ax/y/b", false, false),
    (&["a?c"], "abc", false, true),
    (&["a?c"], "a/c", false, false),
    (&["a?c"], "ac", false, false),
    // `**/` spans directories, including none; a trailing `**` takes everything below.
    (&["deep/**/cache"], "deep/cache", false, true),
    (&["deep/**/cache"], "deep/a/b/cache", true, true),
    (&["deep/**/cache"], "deep/a/b/other", false, false),
    (&["deep/**/cache"], "x/deep/cache", false, false),
    (&["**/x"], "x", false, true),
    (&["**/x"], "a/b/x", false, true),
    (&["docs/**"], "docs/a/b", false, true),
    (&["docs/**"], "docs", false, false),
    // A trailing slash matches directories only.
    (&["node_modules/"], "node_modules", true, true),
    (&["node_modules/"], "node_modules", false, false),
    (&["node_modules/"], "pkg/node_modules", true, true),
    // Blank lines, comments and padding are skipped or trimmed.
    (&["", "  ", "# comment", "  *.log  "], "a.log", false, true),
    (&["# *.log"], "a.log", false, false),
    (&["/", "!", "!/"], "a", false, false),
    // Characters that mean something in other glob dialects are literal here.
    (&["a.b"], "axb", false, false),
    (&["a.b"], "a.b", false, true),
    (&["a(b)+[c]{d}^$|\\"], "a(b)+[c]{d}^$|\\", false, true),
    (&["[ab]"], "a", false, false),
    // Line terminators are not matched by `**`, as with the regular expressions it replaced.
    (&["a**"], "a\nb", false, false),
    (&["a*"], "a\nb", false, true),
];

#[test]
fn the_last_matching_pattern_decides() {
    for (patterns, path, directory, excluded) in CASES {
        assert_eq!(
            Ignore::new(patterns).excludes(path, *directory),
            *excluded,
            "{patterns:?} on {path} (directory: {directory})"
        );
    }
}

#[test]
fn many_stars_do_not_blow_up() {
    let ignore = Ignore::new(&["*a*a*a*a*a*a*a*a*a*a*a*a*a*b"]);
    assert!(!ignore.excludes(&"a".repeat(300), false));
}
