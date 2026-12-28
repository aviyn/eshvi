//! The chrome is drawn with `ui::style`'s tokens, in eshvi-n's files and the shared ones.

/// The files that draw the chrome: strips, tabs, the title bar, popups,
/// the explorer. (The renderer and the popup theme derive their colors
/// and aren't in it.)
const CHROME: &[(&str, &str)] = &[
    ("app/tabs.rs", include_str!("app/tabs.rs")),
    ("tab_strip.rs", include_str!("../../ui/src/tab_strip.rs")),
    ("status_bar.rs", include_str!("../../ui/src/status_bar.rs")),
    ("app/file_pill.rs", include_str!("app/file_pill.rs")),
    ("bottom_panel.rs", include_str!("../../ui/src/bottom_panel.rs")),
    ("app/chrome.rs", include_str!("app/chrome.rs")),
    ("app/status.rs", include_str!("app/status.rs")),
    ("agent_strip.rs", include_str!("../../ui/src/agent_strip.rs")),
    ("agent_panel.rs", include_str!("../../ui/src/agent_panel.rs")),
    ("app/actions.rs", include_str!("app/actions.rs")),
    ("app/layout.rs", include_str!("app/layout.rs")),
    ("changes_popup.rs", include_str!("../../ui/src/changes_popup.rs")),
    ("diff_view/paint.rs", include_str!("../../ui/src/diff_view/paint.rs")),
    ("app/diff.rs", include_str!("app/diff.rs")),
    ("messages.rs", include_str!("../../ui/src/messages.rs")),
    ("preview.rs", include_str!("../../preview/src/lib.rs")),
    ("lsp_popups.rs", include_str!("../../ui/src/lsp_popups.rs")),
    ("popupmenu.rs", include_str!("../../ui/src/popupmenu.rs")),
    ("picker.rs", include_str!("../../ui/src/picker.rs")),
    ("picker/preview.rs", include_str!("../../ui/src/picker/preview.rs")),
    ("cmdline.rs", include_str!("../../ui/src/cmdline.rs")),
    ("explorer_view.rs", include_str!("../../ui/src/explorer_view.rs")),
    ("scm_view.rs", include_str!("../../ui/src/scm_view.rs")),
    ("side_bar.rs", include_str!("../../ui/src/side_bar.rs")),
    ("tree_view.rs", include_str!("../../ui/src/tree_view.rs")),
    ("terminal_view.rs", include_str!("../../ui/src/terminal_view.rs")),
];

/// The arguments of the call whose "(" is at `open`, split at top-level
/// commas.
fn args(text: &str, open: usize) -> Vec<&str> {
    let (mut depth, mut start, mut out) = (0, open + 1, Vec::new());
    for (i, c) in text[open..].char_indices() {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => {
                depth -= 1;
                if depth == 0 {
                    out.push(text[start..open + i].trim());
                    return out;
                }
            }
            ',' if depth == 1 => {
                out.push(text[start..open + i].trim());
                start = open + i + 1;
            }
            _ => {}
        }
    }
    out
}

fn is_number(arg: &str) -> bool {
    arg.trim_end_matches("_f32").parse::<f32>().is_ok()
}

/// Literal shades, radii, strokes and margins in `text`: (line, call).
fn literal_styles(text: &str) -> Vec<(usize, String)> {
    // Comments out (a "//" in a string would cut it short; none here).
    let text: String = text.lines().map(|l| l.split("//").next().unwrap_or("")).collect::<Vec<_>>().join("\n");
    // (call, which argument, whether 0 is fine: a square fill)
    let checks: &[(&str, usize, bool)] = &[
        ("mix(", 2, false),
        ("rect_filled(", 1, true),
        ("rect_stroke(", 1, true),
        (".rect(", 1, true),
        ("Stroke::new(", 0, false),
        ("CornerRadius::same(", 0, true),
        (".corner_radius(", 0, true),
        ("Margin::same(", 0, false),
        ("Margin::symmetric(", 0, false),
        (".inner_margin(", 0, false),
    ];
    let mut found = Vec::new();
    for &(call, n, zero_ok) in checks {
        for (at, _) in text.match_indices(call) {
            // `fn mix(` and the like are definitions, not uses.
            if text[..at].ends_with("fn ") {
                continue;
            }
            let args = args(&text, at + call.len() - 1);
            let Some(arg) = args.get(n) else { continue };
            let zero = arg.trim_end_matches("_f32").parse::<f32>().is_ok_and(|v| v == 0.0);
            if is_number(arg) && !(zero && zero_ok) {
                let line = text[..at].matches('\n').count() + 1;
                found.push((line, format!("{call}… {arg}")));
            }
        }
    }
    found.sort();
    found
}

#[test]
fn chrome_uses_style_tokens() {
    let mut bad = Vec::new();
    for (file, text) in CHROME {
        for (line, call) in literal_styles(text) {
            bad.push(format!("{file}:{line}: {call}"));
        }
    }
    assert!(bad.is_empty(), "draw these with style.rs's tokens:\n{}", bad.join("\n"));
}

#[test]
fn the_check_finds_literals() {
    let text = "let a = mix(x, y, 0.12);\nlet b = mix(x, y, style::HOVER);\np.rect_filled(r, 4.0, c);\np.rect_filled(r, 0.0, c);\n// mix(x, y, 0.3)\nStroke::new(1.4, c)";
    let found: Vec<usize> = literal_styles(text).into_iter().map(|(l, _)| l).collect();
    assert_eq!(found, vec![1, 3, 6]);
}
