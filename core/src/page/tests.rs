use std::time::{Duration, Instant};

use super::*;

fn text(row: &Row) -> String {
    match &row.kind {
        Kind::Text { rich, .. } | Kind::Summary { rich, .. } => plain(rich),
        Kind::Title(_, title) => title.clone(),
        Kind::Code { code, lines } => code.lines[lines.clone()].join("\n"),
        Kind::Cells { cells, .. } => cells.iter().map(plain).collect::<Vec<_>>().join("|"),
        Kind::Math(source) | Kind::Diagram(source) => source.clone(),
        Kind::Rule => "---".into(),
    }
}

fn texts(page: &Page) -> Vec<String> {
    page.rows.iter().map(text).collect()
}

fn pictures(page: &Page) -> Vec<&Picture> {
    let rich = page.rows.iter().flat_map(|row| match &row.kind {
        Kind::Text { rich, .. } | Kind::Summary { rich, .. } => vec![rich],
        Kind::Cells { cells, .. } => cells.iter().collect(),
        _ => Vec::new(),
    });
    let pieces = rich.flatten();
    pieces.filter_map(|piece| if let Piece::Media(picture) = piece { Some(picture) } else { None }).collect()
}

fn links(page: &Page) -> Vec<String> {
    let rich =
        page.rows.iter().filter_map(|row| if let Kind::Text { rich, .. } = &row.kind { Some(rich) } else { None });
    rich.flatten()
        .flat_map(|piece| match piece {
            Piece::Text(text) => text.links.iter().map(|(_, link)| link.clone()).collect(),
            Piece::Small { link, .. } => link.iter().cloned().collect::<Vec<_>>(),
            _ => Vec::new(),
        })
        .collect()
}

#[test]
fn headings_get_anchors_and_lines() {
    let page = read("# Plan\n\nText\n\n## Next steps\n\n## Next steps\n");
    assert_eq!(texts(&page), ["Plan", "Text", "Next steps", "Next steps"]);
    assert_eq!(page.rows.iter().map(|row| row.line).collect::<Vec<_>>(), [1, 3, 5, 7]);
    assert_eq!(
        (page.anchor("plan"), page.anchor("next-steps"), page.anchor("next-steps-1")),
        (Some(0), Some(2), Some(3))
    );
    assert_eq!((page.row_at(4), page.row_at(6), page.row_at(99)), (1, 2, 3));
}

#[test]
fn styles_cover_their_words() {
    let page = read("a **b** *c* ~~d~~ `e` ==f== <kbd>g</kbd> <u>h</u>");
    let Kind::Text { rich, .. } = &page.rows[0].kind else { panic!() };
    let [Piece::Text(text)] = rich.as_slice() else { panic!("{rich:?}") };
    let of =
        |word: &str| text.styles.iter().find(|(range, _)| &text.text[range.clone()] == word).map(|(_, style)| *style);
    assert!(of("b").unwrap().bold && of("c").unwrap().italic && of("d").unwrap().strike);
    assert!(of("e").unwrap().code && of("f").unwrap().mark && of("g").unwrap().key && of("h").unwrap().underline);
}

#[test]
fn lists_nest_and_keep_their_markers() {
    let page = read("- [x] done\n- [ ] open\n  1. one\n  2. two\n     more\n\n7. seven\n8. eight\n");
    let markers: Vec<_> = page
        .rows
        .iter()
        .map(|row| match row.frames.last() {
            Some(Frame::Item(marker, _)) => marker.clone(),
            other => panic!("{other:?}"),
        })
        .collect();
    let number = |text: &str| Some(Marker::Number(text.into()));
    let expected =
        [Some(Marker::Task(true)), Some(Marker::Task(false)), number("1."), number("2."), number("7."), number("8.")];
    assert_eq!(markers, expected);
    assert_eq!(page.rows[2].frames.len(), 2);
    assert_eq!(page.rows[2].shared, 1);
    assert_eq!(text(&page.rows[3]), "two more");
}

#[test]
fn tables_keep_alignment_and_width() {
    let page = read("| Name | Size |\n|:--|--:|\n| alpha beta | 12 |\n| x | 3 |\n");
    assert_eq!(texts(&page), ["Name|Size", "alpha beta|12", "x|3"]);
    let Kind::Cells { table, header, .. } = &page.rows[0].kind else { panic!() };
    assert!(*header);
    assert_eq!(table.columns, [(Align::Left, 10, 5), (Align::Right, 4, 4)]);
    let html = read("<table><tr><th>A</th><th align=right>B</th></tr><tr><td>1<td>2</table>");
    assert_eq!(texts(&html), ["A|B", "1|2"]);
}

#[test]
fn quotes_alerts_and_code() {
    let page = read("> quoted\n>\n> > deeper\n\n> [!WARNING]\n> careful\n\n```rust\nlet a = 1;\n```\n\n---\n");
    assert_eq!(texts(&page), ["quoted", "deeper", "Warning", "careful", "let a = 1;", "---"]);
    assert_eq!(page.rows[1].frames, [Frame::Quote, Frame::Quote]);
    assert_eq!(page.rows[3].frames, [Frame::Alert(Alert::Warning)]);
    let Kind::Code { code, .. } = &page.rows[4].kind else { panic!() };
    assert_eq!(code.language, "rust");
}

#[test]
fn long_code_is_cut_into_rows() {
    let page = read(&format!("```\n{}```\n", "line\n".repeat(100)));
    let lines: Vec<_> = page.rows.iter().map(|row| row.line).collect();
    assert_eq!(lines, [1, 42, 82]);
    assert!(page.rows[1..].iter().all(|row| row.gap == 0.0));
}

#[test]
fn front_matter_math_and_diagrams() {
    let page = read(
        "---\ntitle: Plan\n---\n\nInline $a^2$ text\n\n$$\nx = 1\n$$\n\n```mermaid\npie\n```\n\n```math\ny\n```\n",
    );
    assert_eq!(texts(&page), ["title: Plan", "Inline a^2 text", "x = 1", "pie\n", "y"]);
    assert!(matches!(page.rows[2].kind, Kind::Math(_)) && matches!(page.rows[3].kind, Kind::Diagram(_)));
    assert!(matches!(page.rows[4].kind, Kind::Math(_)));
}

#[test]
fn footnotes_link_both_ways() {
    let page = read("Word[^a] here.\n\n[^a]: The note.\n");
    assert_eq!(texts(&page), ["Word[1] here.", "---", "The note. ↑"]);
    assert_eq!(links(&page), ["#fn-a", "#fnref-a"]);
    assert_eq!((page.anchor("fnref-a"), page.anchor("fn-a")), (Some(0), Some(2)));
}

#[test]
fn html_blocks_and_folds() {
    let source = "<details open>\n<summary>More</summary>\n\nInside **bold**\n\n<details><summary>Deep</summary>\n\nHidden\n\n</details>\n\n</details>\n\nAfter\n";
    let page = read(source);
    assert_eq!(texts(&page), ["More", "Inside bold", "Deep", "Hidden", "After"]);
    let folds: Vec<_> = page.rows.iter().map(|row| row.folds.len()).collect();
    assert_eq!(folds, [0, 1, 1, 2, 0]);
    assert_eq!(page.open, page.rows[1].folds);
    let page =
        read("<p align=\"center\">\n  <img src=\"logo.png\" width=\"50%\" height=\"40\" alt=\"Logo\">\n</p>\n\nEnd\n");
    assert_eq!(page.rows[0].align, Align::Center);
    assert_eq!(page.rows[1].align, Align::Left);
    let picture = pictures(&page)[0];
    assert_eq!(
        (picture.src.as_str(), picture.width, picture.height),
        ("logo.png", Some(Length::Share(0.5)), Some(40.0))
    );
}

#[test]
fn scripts_and_frames_leave_nothing() {
    let page = read(
        "<script>steal()</script>\n\n<iframe src=\"https://example.com\">x</iframe>\n\n<svg><text>y</text></svg>\n\nEnd\n",
    );
    assert_eq!(texts(&page), ["End"]);
}

#[test]
fn pictures_and_videos() {
    let page = read(
        "![A *cat*](img/cat.png) [![b](b.svg)](https://example.com) ![](clip.mp4)\n\n<video src=\"a.webm\" width=\"300\"></video>\n",
    );
    let found = pictures(&page);
    let sources: Vec<_> = found.iter().map(|picture| (picture.src.as_str(), picture.video)).collect();
    assert_eq!(sources, [("img/cat.png", false), ("b.svg", false), ("clip.mp4", true), ("a.webm", true)]);
    assert_eq!(found[0].alt, "A cat");
    assert_eq!(found[1].link.as_deref(), Some("https://example.com"));
}

#[test]
fn links_go_to_safe_places() {
    let file = |path: &str, anchor: Option<&str>| Place::File { path: path.into(), anchor: anchor.map(Into::into) };
    assert_eq!(place("https://example.com/a"), Place::Web("https://example.com/a".into()));
    assert_eq!(place("#next%20steps"), Place::Here("next steps".into()));
    assert_eq!(place("../a%20b.md#top"), file("../a b.md", Some("top")));
    assert_eq!(place("file:///tmp/a.md"), file("/tmp/a.md", None));
    for hostile in
        ["javascript:alert(1)", "vscode://x", "//host/share", "\\\\host\\share", "file:////host/a", "%2F%2Fhost/a"]
    {
        assert_eq!(place(hostile), Place::Blocked, "{hostile}");
    }
}

#[test]
fn remote_files_stay_in_the_project() {
    assert_eq!(beside("docs/a.md", "../img/x.png").as_deref(), Some("img/x.png"));
    assert_eq!(beside("docs/a.md", "./b.md").as_deref(), Some("docs/b.md"));
    assert_eq!(beside("docs/a.md", "/b.md").as_deref(), Some("b.md"));
    assert_eq!(beside("a.md", "../b.md"), None);
    assert_eq!(beside("docs/a.md", "../../b.md"), None);
}

#[test]
fn copies_what_is_selected() {
    let page = read("# Title\n\nOne **two** three\n\n- a\n- b\n\n| x | y |\n|---|---|\n| 1 | 2 |\n");
    let whole = page.copied((0, 0, 0, 0), (usize::MAX, usize::MAX, usize::MAX, usize::MAX), |_| false);
    assert_eq!(whole, "Title\n\nOne two three\n\na\nb\n\nx\ty\n1\t2");
    let middle = read("<p align=\"center\">one two <a href=\"b.md\">three</a></p>\n");
    assert_eq!(middle.copied((0, 0, 1, 0), (0, 0, 2, 3), |_| false), "two thr");
    assert_eq!(page.copied((1, 0, 0, 4), (1, 0, 0, 7), |_| false), "two");
}

#[test]
fn hostile_input_ends() {
    let sources = [
        "> ".repeat(20000),
        "[".repeat(50000),
        "*a ".repeat(50000),
        "<div>".repeat(20000),
        "<table><tr><td>".repeat(5000),
        format!("{}\n", "- ".repeat(5000)),
        "$".repeat(50000),
        "\u{0}\u{202e}\u{feff}".repeat(1000),
    ];
    for source in sources {
        let start = Instant::now();
        let page = read(&source);
        assert!(page.rows.iter().all(|row| row.frames.len() <= 12));
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "{:?} {:?}",
            &source[..4.min(source.len())],
            start.elapsed()
        );
    }
}

#[test]
fn a_long_file_is_read_fast() {
    let part =
        "## Part\n\nSome *words* with a [link](a.md) and `code`.\n\n- one\n- two\n\n```rust\nlet a = 1;\n```\n\n";
    let start = Instant::now();
    let page = read(&part.repeat(10000));
    assert_eq!(page.rows.len(), 50000);
    assert!(start.elapsed() < Duration::from_secs(20), "{:?}", start.elapsed());
}

#[test]
fn draws_math_and_diagrams_without_the_network() {
    let colors = draw::Colors::of(&crate::theme::resolve("nucli", true, &[]));
    let formula = draw::math("\\frac{a}{b}".into(), true, 16.0, colors).unwrap();
    assert!(formula.width > 5.0 && formula.height > 10.0);
    assert!(draw::math("\\frac{a".into(), true, 16.0, colors).is_err());
    let kinds = [
        "flowchart LR\n  a[One] --> b{Two?}\n  b -->|yes| c[(Three)]",
        "sequenceDiagram\n  Ann->>Bob: hello\n  Note over Ann,Bob: a note",
        "classDiagram\n  Page *-- Row\n  class Row {\n    +int line\n  }",
        "stateDiagram-v2\n  [*] --> Idle\n  Idle --> Busy: start\n  Busy --> [*]",
        "erDiagram\n  BED ||--o{ PLANT : holds",
        "gantt\n  dateFormat YYYY-MM-DD\n  section Work\n  Dig :a, 2031-03-01, 3d",
        "pie title Beds\n  \"Beans\" : 40\n  \"Peas\" : 60",
        "mindmap\n  root((Garden))\n    Beds\n    Tools",
        "gitGraph\n  commit\n  branch fix\n  commit\n  checkout main\n  merge fix",
        "journey\n  title Day\n  section Morning\n    Water: 5: Ann",
        "timeline\n  title Year\n  March : Dig\n  May : Plant",
        "quadrantChart\n  x-axis Low --> High\n  y-axis Bad --> Good\n  A: [0.3, 0.6]",
        "flowchart LR\n  a[One] --> b\n  click a href \"https://example.com\" \"Tip\" _blank\n  click b call go()",
        "xychart-beta\n  x-axis [a, b, c]\n  y-axis 0 --> 10\n  bar [2, 5, 9]",
    ];
    for kind in kinds {
        let diagram = draw::diagram(kind.into(), colors);
        assert!(
            diagram.is_ok_and(|diagram| diagram.width > 30.0),
            "{kind} {:?}",
            draw::diagram(kind.into(), colors).err()
        );
    }
    assert!(draw::diagram("nonsense".into(), colors).is_err());
}
