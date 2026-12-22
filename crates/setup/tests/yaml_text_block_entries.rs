//! Hermes setup: another server's entry may end in a text block (`|`), whose lines can start with `#`
//! or be blank. They are that entry's text, not comments after the table.

use craft_anything_setup::yaml::{parse, set, try_remove};
use serde_json::json;

#[test]
fn a_text_block_that_ends_the_table_keeps_its_last_lines() {
    let entry = json!({"command": "c", "args": ["mcp"], "enabled": true});
    for text in [
        "mcp_servers:\n  other:\n    env:\n      SCRIPT: |\n        echo hi\n        # keep\n",
        "mcp_servers:\n  other:\n    script: |\n      echo hi\n\n      # keep\n\n# about the model\nmodel: x\n",
        "mcp_servers:\r\n  other:\r\n    script: |\r\n      # only this\r\nmodel: x\r\n",
        // `|+` keeps the blank lines at its end.
        "mcp_servers:\n  other:\n    script: |+\n      echo hi\n\n\nmodel: x\n",
        "mcp_servers:\n  other:\n    script: |\n      echo hi\n      # no line break after this",
    ] {
        let new = set(text, "mcp_servers", "craft-anything", &entry).unwrap();
        let mut want = parse(text).unwrap();
        want["mcp_servers"]["craft-anything"] = entry.clone();
        assert_eq!(parse(&new).unwrap(), want, "{new}");
        let removed = try_remove(&new, "mcp_servers", "craft-anything").unwrap().unwrap();
        assert_eq!(removed.trim_end(), text.trim_end());
    }
}

/// A comment that does belong after the table stays there.
#[test]
fn a_comment_after_the_table_stays_after_our_entry() {
    let entry = json!({"command": "c"});
    let text = "mcp_servers:\n  other:\n    command: x\n    # about other\n\n# about the model\nmodel: x\n";
    let new = set(text, "mcp_servers", "craft-anything", &entry).unwrap();
    assert!(new.ends_with("\n# about the model\nmodel: x\n"), "{new}");
}
