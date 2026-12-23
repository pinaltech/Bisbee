//! Turns the HTML and the plain text of messages into something that can be laid out.

use linkify::{LinkFinder, LinkKind};
use matrix_sdk::ruma::{
    events::room::message::{FormattedBody, MessageFormat},
    html::{Html, NodeData, NodeRef},
};
use std::ops::Range;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Style {
    pub bold: bool,
    pub italic: bool,
    pub strikethrough: bool,
    pub underline: bool,
    pub code: bool,
    pub link: bool,
    /// A link to a person.
    pub mention: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum BlockKind {
    #[default]
    Paragraph,
    Heading,
    /// With what is in front of it, such as `•` or `2.`, and how deep it is nested.
    Item(String, usize),
    Quote,
    Code,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Block {
    pub kind: BlockKind,
    pub text: String,
    /// The parts that don't look like the rest.
    pub styles: Vec<(Range<usize>, Style)>,
    pub links: Vec<(Range<usize>, String)>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rich {
    pub blocks: Vec<Block>,
}

impl Rich {
    pub fn new(body: &str, formatted: Option<&FormattedBody>) -> Self {
        let rich = formatted
            .filter(|formatted| formatted.format == MessageFormat::Html)
            .map(|formatted| Self::from_html(&formatted.body));
        match rich {
            Some(rich) if !rich.blocks.is_empty() => rich,
            _ => Self::from_plain(body),
        }
    }

    pub fn from_plain(text: &str) -> Self {
        let mut writer = Writer::default();
        writer.write(text.trim_end(), Style::default(), None);
        writer.finish()
    }

    pub fn from_html(html: &str) -> Self {
        let html = Html::parse(html);
        html.sanitize();
        let mut writer = Writer::default();
        for node in html.children() {
            writer.visit(&node, &Place::default());
        }
        writer.finish()
    }

    /// The text without its formatting.
    pub fn plain(&self) -> String {
        let lines: Vec<_> = self
            .blocks
            .iter()
            .map(|block| block.text.as_ref())
            .collect();
        lines.join("\n")
    }

    pub fn is_empty(&self) -> bool {
        self.blocks.is_empty()
    }
}

/// What a piece of text is inside of.
#[derive(Clone, Default)]
struct Place {
    style: Style,
    link: Option<String>,
    is_quote: bool,
    is_code: bool,
    depth: usize,
}

#[derive(Default)]
struct Writer {
    blocks: Vec<Block>,
    current: Block,
}

impl Writer {
    fn finish(mut self) -> Rich {
        self.end_block();
        Rich {
            blocks: self.blocks,
        }
    }

    fn end_block(&mut self) {
        let mut block = std::mem::take(&mut self.current);
        let length = block.text.trim_end().len();
        block.text.truncate(length);
        if block.text.is_empty() {
            return;
        }
        for (range, _) in &mut block.styles {
            range.end = range.end.min(length);
        }
        for (range, _) in &mut block.links {
            range.end = range.end.min(length);
        }
        block.styles.retain(|(range, _)| range.start < range.end);
        block.links.retain(|(range, _)| range.start < range.end);
        self.blocks.push(block);
    }

    fn start_block(&mut self, kind: BlockKind) {
        self.end_block();
        self.current.kind = kind;
    }

    fn write(&mut self, text: &str, style: Style, link: Option<&str>) {
        if style.code || link.is_some() {
            self.push(text, style, link);
            return;
        }
        // Addresses in plain text become links.
        let mut finder = LinkFinder::new();
        finder.kinds(&[LinkKind::Url]);
        for span in finder.spans(text) {
            let is_link = span.kind().is_some();
            self.push(
                span.as_str(),
                Style {
                    link: is_link,
                    ..style
                },
                is_link.then(|| span.as_str()),
            );
        }
    }

    fn push(&mut self, text: &str, style: Style, link: Option<&str>) {
        let start = self.current.text.len();
        self.current.text.push_str(text);
        let range = start..self.current.text.len();
        if range.is_empty() {
            return;
        }
        if style != Style::default() {
            self.current.styles.push((range.clone(), style));
        }
        if let Some(link) = link {
            self.current.links.push((range, link.to_owned()));
        }
    }

    fn visit_children(&mut self, node: &NodeRef, place: &Place) {
        for child in node.children() {
            self.visit(&child, place);
        }
    }

    fn visit(&mut self, node: &NodeRef, place: &Place) {
        let element = match node.data() {
            NodeData::Text(text) => {
                let text = text.borrow();
                self.visit_text(&text, place);
                return;
            }
            NodeData::Element(element) => element,
            _ => {
                self.visit_children(node, place);
                return;
            }
        };
        let attribute = |name: &str| {
            element
                .attrs
                .borrow()
                .iter()
                .find(|attribute| &*attribute.name.local == name)
                .map(|attribute| attribute.value.to_string())
        };
        let mut place = place.clone();
        match &*element.name.local {
            "b" | "strong" => place.style.bold = true,
            "i" | "em" => place.style.italic = true,
            "u" | "ins" => place.style.underline = true,
            "s" | "del" | "strike" => place.style.strikethrough = true,
            "code" if !place.is_code => place.style.code = true,
            "a" => {
                if let Some(href) = attribute("href") {
                    place.style.link = true;
                    place.style.mention =
                        href.starts_with("https://matrix.to/#/@") || href.starts_with("matrix:u/");
                    place.link = Some(href);
                }
            }
            "br" => {
                self.current.text.push('\n');
                return;
            }
            "hr" => {
                self.end_block();
                return;
            }
            "img" => {
                if let Some(text) = attribute("alt") {
                    self.push(&text, place.style, None);
                }
                return;
            }
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                self.start_block(BlockKind::Heading);
                self.visit_children(node, &place);
                self.end_block();
                return;
            }
            "pre" => {
                self.start_block(BlockKind::Code);
                place.is_code = true;
                self.visit_children(node, &place);
                self.end_block();
                return;
            }
            "blockquote" => {
                place.is_quote = true;
                self.start_block(BlockKind::Quote);
                self.visit_children(node, &place);
                self.end_block();
                return;
            }
            list @ ("ul" | "ol") => {
                let mut number = attribute("start")
                    .and_then(|start| start.parse::<i64>().ok())
                    .unwrap_or(1);
                self.end_block();
                place.depth += 1;
                for item in node.children() {
                    if item.as_element().is_none() {
                        continue;
                    }
                    let marker = if list == "ol" {
                        format!("{number}.")
                    } else {
                        "•".to_owned()
                    };
                    self.start_block(BlockKind::Item(marker, place.depth - 1));
                    // Its paragraphs belong to it.
                    for child in item.children() {
                        let is_paragraph = child
                            .as_element()
                            .is_some_and(|child| &*child.name.local == "p");
                        if is_paragraph {
                            self.visit_children(&child, &place);
                        } else {
                            self.visit(&child, &place);
                        }
                    }
                    self.end_block();
                    number += 1;
                }
                return;
            }
            "p" | "div" | "table" | "tr" | "details" | "summary" => {
                self.start_block(if place.is_quote {
                    BlockKind::Quote
                } else {
                    BlockKind::Paragraph
                });
                self.visit_children(node, &place);
                self.end_block();
                return;
            }
            "td" | "th" => {
                self.visit_children(node, &place);
                self.current.text.push_str("  ");
                return;
            }
            _ => {}
        }
        self.visit_children(node, &place);
    }

    fn visit_text(&mut self, text: &str, place: &Place) {
        if place.is_code {
            self.push(text, Style::default(), None);
            return;
        }
        // White space collapses, as in a browser.
        let mut collapsed = String::with_capacity(text.len());
        let mut was_space = self
            .current
            .text
            .chars()
            .next_back()
            .is_none_or(char::is_whitespace);
        for character in text.chars() {
            let is_space = matches!(character, ' ' | '\n' | '\t' | '\r');
            if !is_space {
                collapsed.push(character);
            } else if !was_space {
                collapsed.push(' ');
            }
            was_space = is_space;
        }
        if place.is_quote && self.current.text.is_empty() {
            self.current.kind = BlockKind::Quote;
        }
        self.write(&collapsed, place.style, place.link.as_deref());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_links_in_plain_text() {
        let rich = Rich::from_plain("see https://matrix.org, ok?\n");
        assert_eq!(rich.blocks.len(), 1);
        let block = &rich.blocks[0];
        assert_eq!(block.text, "see https://matrix.org, ok?");
        assert_eq!(block.links, [(4..22, "https://matrix.org".to_owned())]);
    }

    #[test]
    fn reads_inline_styles() {
        let rich = Rich::from_html("a <strong>b <em>c</em></strong> <code>d</code>");
        let block = &rich.blocks[0];
        assert_eq!(block.text, "a b c d");
        assert!(block.styles[0].1.bold && !block.styles[0].1.italic);
        assert!(block.styles[1].1.bold && block.styles[1].1.italic);
        assert!(block.styles[2].1.code);
    }

    #[test]
    fn reads_blocks() {
        let rich = Rich::from_html(
            "<h1>T</h1>\n<p>one</p>\n<ul>\n<li>x</li>\n<li><p>y</p></li>\n</ul><ol start=\"3\"><li>z</li></ol>\
             <blockquote>\n<p>q</p>\n</blockquote><pre><code>a\n  b\n</code></pre>",
        );
        let kinds: Vec<_> = rich
            .blocks
            .iter()
            .map(|block| (block.kind.clone(), block.text.as_str()))
            .collect();
        assert_eq!(
            kinds,
            [
                (BlockKind::Heading, "T"),
                (BlockKind::Paragraph, "one"),
                (BlockKind::Item("•".into(), 0), "x"),
                (BlockKind::Item("•".into(), 0), "y"),
                (BlockKind::Item("3.".into(), 0), "z"),
                (BlockKind::Quote, "q"),
                (BlockKind::Code, "a\n  b"),
            ]
        );
    }

    #[test]
    fn knows_mentions_and_drops_scripts() {
        let rich = Rich::from_html(
            "<script>evil()</script><a href=\"https://matrix.to/#/@ada:example.org\">Ada</a> hi",
        );
        let block = &rich.blocks[0];
        assert!(block.text.ends_with("Ada hi"), "{}", block.text);
        assert!(block.styles.iter().any(|(_, style)| style.mention));
    }
}
