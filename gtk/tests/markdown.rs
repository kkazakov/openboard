#![allow(dead_code)]
#[path = "../src/markdown.rs"]
mod markdown;

use markdown::Block;

#[test]
fn headings_paragraphs_lists_checklists_quotes_and_fences() {
    let text = "# Title\n\nA paragraph with **bold** text.\n\n- one\n- two\n\n- [x] done\n- [ ] todo\n\n> quoted line\n\n```rust\nfn main() {}\n```\n";
    let blocks = markdown::blocks(text);
    assert_eq!(
        blocks.first(),
        Some(&Block::Heading {
            level: 1,
            text: "Title".into()
        })
    );
    assert!(blocks.iter().any(
        |block| matches!(block, Block::Paragraph(text) if text == "A paragraph with bold text.")
    ));
    assert!(blocks.contains(&Block::ListItem {
        checked: None,
        text: "one".into(),
        depth: 0
    }));
    assert!(blocks.contains(&Block::ListItem {
        checked: None,
        text: "two".into(),
        depth: 0
    }));
    assert!(blocks.contains(&Block::ListItem {
        checked: Some(true),
        text: "done".into(),
        depth: 0
    }));
    assert!(blocks.contains(&Block::ListItem {
        checked: Some(false),
        text: "todo".into(),
        depth: 0
    }));
    assert!(blocks.contains(&Block::Quote("quoted line".into())));
    assert!(blocks.contains(&Block::Code {
        language: "rust".into(),
        text: "fn main() {}\n".into()
    }));
}

#[test]
fn empty_and_plain_text_are_safe() {
    assert!(markdown::blocks("").is_empty());
    assert_eq!(
        markdown::blocks("hello"),
        vec![Block::Paragraph("hello".into())]
    );
}
