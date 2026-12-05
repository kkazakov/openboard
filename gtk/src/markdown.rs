//! A small, native Markdown preview. Notes stay source text in a `GtkTextView`; this module renders
//! them as read-only GTK widgets for headings, paragraphs, lists (including checklists), quotes, and
//! fenced code. There is no webview and no live formatting.

use gtk::prelude::*;
use gtk::{Align, Box as GtkBox, CheckButton, Label, Orientation, Separator};
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};

/// One block of the preview. The parser is kept separate from GTK so it can be tested on its own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    Heading {
        level: u8,
        text: String,
    },
    Paragraph(String),
    ListItem {
        checked: Option<bool>,
        text: String,
        depth: usize,
    },
    Quote(String),
    Code {
        language: String,
        text: String,
    },
    Rule,
}

pub fn blocks(markdown: &str) -> Vec<Block> {
    let options =
        Options::ENABLE_TASKLISTS | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TABLES;
    let mut blocks = Vec::new();
    let mut heading: Option<(u8, String)> = None;
    let mut paragraph = String::new();
    let mut quote = String::new();
    let mut in_quote = false;
    let mut code: Option<(String, String)> = None;
    let mut list_item: Option<(Option<bool>, String, usize)> = None;
    let mut depth = 0usize;
    let mut pending_check: Option<bool> = None;
    for event in Parser::new_ext(markdown, options) {
        match event {
            Event::Start(Tag::Heading { level, .. }) => {
                heading = Some((heading_level(level), String::new()))
            }
            Event::End(TagEnd::Heading(_)) => {
                if let Some((level, text)) = heading.take() {
                    blocks.push(Block::Heading {
                        level,
                        text: text.trim().to_string(),
                    });
                }
            }
            Event::Start(Tag::Paragraph) => paragraph.clear(),
            Event::End(TagEnd::Paragraph) => {
                if let Some((checked, mut text, item_depth)) = list_item.take() {
                    text.push_str(paragraph.trim());
                    blocks.push(Block::ListItem {
                        checked,
                        text: text.trim().to_string(),
                        depth: item_depth,
                    });
                } else if !paragraph.trim().is_empty() {
                    blocks.push(Block::Paragraph(paragraph.trim().to_string()));
                }
                paragraph.clear();
            }
            Event::Start(Tag::BlockQuote(_)) => {
                in_quote = true;
                quote.clear();
            }
            Event::End(TagEnd::BlockQuote(_)) => {
                in_quote = false;
                if !quote.trim().is_empty() {
                    blocks.push(Block::Quote(quote.trim().to_string()));
                }
                quote.clear();
            }
            Event::Start(Tag::CodeBlock(kind)) => {
                let language = match kind {
                    pulldown_cmark::CodeBlockKind::Fenced(info) => info.to_string(),
                    pulldown_cmark::CodeBlockKind::Indented => String::new(),
                };
                code = Some((language, String::new()));
            }
            Event::End(TagEnd::CodeBlock) => {
                if let Some((language, text)) = code.take() {
                    blocks.push(Block::Code { language, text });
                }
            }
            Event::Start(Tag::List(_)) => depth += 1,
            Event::End(TagEnd::List(_)) => {
                depth = depth.saturating_sub(1);
                if let Some((checked, text, item_depth)) = list_item.take()
                    && !text.trim().is_empty()
                {
                    blocks.push(Block::ListItem {
                        checked,
                        text: text.trim().to_string(),
                        depth: item_depth,
                    });
                }
            }
            Event::Start(Tag::Item) => {
                list_item = Some((pending_check.take(), String::new(), depth.saturating_sub(1)));
            }
            Event::End(TagEnd::Item) => {
                if let Some((checked, text, item_depth)) = list_item.take()
                    && !text.trim().is_empty()
                {
                    blocks.push(Block::ListItem {
                        checked,
                        text: text.trim().to_string(),
                        depth: item_depth,
                    });
                }
            }
            Event::TaskListMarker(checked) => {
                if let Some((slot, _, _)) = list_item.as_mut() {
                    *slot = Some(checked);
                } else {
                    pending_check = Some(checked);
                }
            }
            Event::Rule => blocks.push(Block::Rule),
            Event::Text(text) | Event::Code(text) => {
                if let Some((_, code_text)) = code.as_mut() {
                    code_text.push_str(&text);
                } else if let Some((_, heading_text)) = heading.as_mut() {
                    heading_text.push_str(&text);
                } else if list_item.is_some() {
                    if let Some((_, item_text, _)) = list_item.as_mut() {
                        item_text.push_str(&text);
                    }
                } else if depth > 0 && !in_quote {
                    // A list item without a paragraph (rare) still belongs to the item.
                    if let Some((_, item_text, _)) = list_item.as_mut() {
                        item_text.push_str(&text);
                    } else {
                        paragraph.push_str(&text);
                    }
                } else if in_quote {
                    quote.push_str(&text);
                    quote.push(' ');
                } else {
                    paragraph.push_str(&text);
                }
            }
            Event::SoftBreak | Event::HardBreak => {
                if let Some((_, text)) = code.as_mut() {
                    text.push('\n');
                } else if !paragraph.is_empty() {
                    paragraph.push(' ');
                }
            }
            _ => {}
        }
    }
    blocks
}

fn heading_level(level: pulldown_cmark::HeadingLevel) -> u8 {
    use pulldown_cmark::HeadingLevel;
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

/// Builds the read-only preview widgets. `on_link` is unused for now; links render as their text.
pub fn preview(markdown: &str) -> GtkBox {
    let container = GtkBox::new(Orientation::Vertical, 8);
    container.add_css_class("markdown-preview");
    container.set_margin_top(6);
    container.set_margin_bottom(6);
    container.set_margin_start(2);
    container.set_margin_end(2);
    for block in blocks(markdown) {
        match block {
            Block::Heading { level, text } => {
                let label = Label::new(Some(&text));
                label.set_xalign(0.0);
                label.set_wrap(true);
                label.add_css_class(match level {
                    1 => "title-1",
                    2 => "title-2",
                    3 => "title-3",
                    _ => "title-4",
                });
                container.append(&label);
            }
            Block::Paragraph(text) => {
                let label = Label::new(Some(&text));
                label.set_xalign(0.0);
                label.set_wrap(true);
                label.set_selectable(true);
                container.append(&label);
            }
            Block::ListItem {
                checked,
                text,
                depth,
            } => {
                let row = GtkBox::new(Orientation::Horizontal, 6);
                row.set_margin_start(depth as i32 * 18);
                if let Some(checked) = checked {
                    let check = CheckButton::new();
                    check.set_active(checked);
                    check.set_sensitive(false);
                    check.set_valign(Align::Start);
                    row.append(&check);
                } else {
                    let bullet = Label::new(Some("•"));
                    bullet.set_valign(Align::Start);
                    bullet.add_css_class("dim-label");
                    row.append(&bullet);
                }
                let label = Label::new(Some(&text));
                label.set_xalign(0.0);
                label.set_wrap(true);
                label.set_selectable(true);
                label.set_hexpand(true);
                row.append(&label);
                container.append(&row);
            }
            Block::Quote(text) => {
                let label = Label::new(Some(&text));
                label.set_xalign(0.0);
                label.set_wrap(true);
                label.set_selectable(true);
                label.add_css_class("quote");
                container.append(&label);
            }
            Block::Code { language, text } => {
                if !language.is_empty() {
                    let tag = Label::new(Some(&language));
                    tag.set_xalign(0.0);
                    tag.add_css_class("dim-label");
                    tag.add_css_class("caption");
                    container.append(&tag);
                }
                let label = Label::new(Some(text.trim_end()));
                label.set_xalign(0.0);
                label.set_wrap(false);
                label.set_selectable(true);
                label.add_css_class("code-block");
                let scroller = gtk::ScrolledWindow::new();
                scroller.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Never);
                scroller.set_child(Some(&label));
                scroller.set_hexpand(true);
                container.append(&scroller);
            }
            Block::Rule => container.append(&Separator::new(Orientation::Horizontal)),
        }
    }
    container
}
