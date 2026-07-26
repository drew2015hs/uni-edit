use uni_edit_rs::unified_diff::{self, NO_NEWLINE_MARKER, apply_unified_patch, parse_unified_diff};

#[test]
fn insertion_deletion_multiple_hunks_and_mixed_newlines_are_exact() {
    let inserted =
        unified_diff::parse_and_apply_unified_diff("", "@@ -0,0 +1 @@\n+created\n", "cr").unwrap();
    assert_eq!(inserted.text, "created\r");

    let deleted = unified_diff::parse_and_apply_unified_diff(
        &inserted.text,
        "@@ -1 +0,0 @@\n-created\n",
        "cr",
    )
    .unwrap();
    assert_eq!(deleted.text, "");

    let result = unified_diff::parse_and_apply_unified_diff(
        "alpha\r\nbeta\nomega\r",
        "@@ -2 +2,2 @@\n-beta\n+BETTER\n+added\n",
        "crlf",
    )
    .unwrap();
    assert_eq!(result.text, "alpha\r\nBETTER\r\nadded\r\nomega\r");
}

#[test]
fn exact_coordinates_never_search_for_matching_text() {
    let patch = parse_unified_diff("@@ -2 +2 @@\n-same\n+changed\n").unwrap();
    let error = apply_unified_patch("same\nnot-it\nsame\n", &patch, "lf").unwrap_err();
    assert_eq!(error.code, "patch_context_mismatch");

    let patch = parse_unified_diff("@@ -2 +3 @@\n-b\n+B\n").unwrap();
    let error = apply_unified_patch("a\nb\n", &patch, "lf").unwrap_err();
    assert_eq!(error.code, "patch_coordinate_mismatch");
}

#[test]
fn eof_transitions_require_explicit_markers() {
    let add_final = format!("@@ -1 +1 @@\n-before\n{NO_NEWLINE_MARKER}\n+after\n");
    assert_eq!(
        unified_diff::parse_and_apply_unified_diff("before", &add_final, "lf")
            .unwrap()
            .text,
        "after\n"
    );

    let remove_final = format!("@@ -1 +1 @@\n-before\n+after\n{NO_NEWLINE_MARKER}\n");
    assert_eq!(
        unified_diff::parse_and_apply_unified_diff("before\n", &remove_final, "lf")
            .unwrap()
            .text,
        "after"
    );

    let append = "@@ -1,0 +2 @@\n+new\n";
    assert_eq!(
        unified_diff::parse_and_apply_unified_diff("old", append, "lf")
            .unwrap_err()
            .code,
        "patch_eof_mismatch"
    );
}

#[test]
fn huge_numbers_and_malformed_git_metadata_fail_boundedly() {
    let huge = "9".repeat(5_000);
    let error = parse_unified_diff(&format!("@@ -{huge},0 +0,0 @@\n")).unwrap_err();
    assert_eq!(error.code, "invalid_patch");

    for patch in [
        "diff --git only-one\n--- a\n+++ b\n@@ -1 +1 @@\n-a\n+b\n",
        "diff --git a b\nindex no..hash\n--- a\n+++ b\n@@ -1 +1 @@\n-a\n+b\n",
        "index 12..34\n--- a\n+++ b\n@@ -1 +1 @@\n-a\n+b\n",
        "diff --git a b\n@@ -1 +1 @@\n-a\n+b\n",
    ] {
        assert_eq!(parse_unified_diff(patch).unwrap_err().code, "invalid_patch");
    }
}
