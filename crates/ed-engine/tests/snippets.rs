//! The user's own snippets, from files as VS Code has them.

mod common;

use std::path::Path;

use common::{App, Folder};
use ed_proto::*;
use ed_syntax::Added;

fn menu(app: &App) -> Option<Completion> {
    app.news.iter().rev().find_map(|e| if let Event::Completion(c) = e { Some(c.clone()) } else { None }).flatten()
}

/// The items of the menu, the selected one with a `>`.
fn items(app: &App) -> String {
    let Some(menu) = menu(app) else { return String::new() };
    menu.items.iter().enumerate().map(|(i, item)| if i == menu.selected { format!(">{}", item.label) } else { item.label.clone() }).collect::<Vec<_>>().join(" ")
}

/// A folder with these files for snippets, and an engine with `a.cs` open.
fn with(files: &[(&str, &str)], text: &str) -> (Folder, App) {
    let folder = Folder::new();
    for (name, text) in files {
        let path = folder.0.join("snippets").join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    folder.file("a.cs", text);
    let mut app = App::new(&folder);
    app.languages.add(vec![Added { name: "c_sharp".into(), extensions: vec!["cs".into()], ..Added::default() }]);
    app.send(Command::LanguagesChanged);
    app.open(Path::new("a.cs"));
    (folder, app)
}

#[test]
fn those_of_the_language_and_of_all() {
    let own = r##"{
        // Two words bring it up.
        "For": { "prefix": ["for", "each"], "body": ["for (${1:x}) {", "\t$0", "}"], "description": "A loop" },
        "If": { "prefix": "#if", "body": "#if ${1:A}\n#endif", },
    }"##;
    let package = r#"{ "contributes": { "snippets": [{ "language": ["csharp", "vb"], "path": "./s/one.json" }, { "language": "ruby", "path": "./s/two.json" }] } }"#;
    let one = |word: &str| format!(r#"{{ "{word}": {{ "prefix": "{word}", "body": "{word}!" }} }}"#);
    let files = [
        ("c_sharp.json", own),
        ("all.json", &one("forall")),
        ("ruby.json", &one("forruby")),
        ("csharp/more.json", &one("format")),
        ("friendly/package.json", package),
        ("friendly/s/one.json", &one("forone")),
        ("friendly/s/two.json", &one("fortwo")),
    ];
    let (_folder, mut app) = with(&files, "  forest\n");
    app.keys("ofo");
    assert_eq!(items(&app), ">for forall format forone forest");
    let shown = menu(&app).unwrap();
    assert_eq!((shown.items[0].kind, shown.items[0].detail.as_str()), ("Snippet", "A loop"));
    app.keys("<CR>");
    assert_eq!(app.text(), "  forest\n  for (x) {\n      \n  }");
    app.keys("i<Tab>y<Esc>");
    assert_eq!(app.text(), "  forest\n  for (i) {\n      y\n  }");
    // What it starts with isn't a letter, and all of it is typed.
    app.keys("Go#if");
    assert_eq!(items(&app), ">#if");
    app.keys("<CR>B<Esc>");
    assert!(app.text().ends_with("\n  #if B\n  #endif"), "{}", app.text());
    assert_eq!(app.said(), "");
}

#[test]
fn a_file_that_is_wrong_is_said_once() {
    let (folder, mut app) = with(&[("all.json", r#"{ "a": "#)], "x\n");
    app.keys("ofo<Esc>ofo<Esc>");
    assert_eq!(app.said().matches("can't be read").count(), 1, "{}", app.said());
    std::fs::write(folder.0.join("snippets/all.json"), r#"{ "a": { "prefix": "foo", "body": "$CURRENT_YEAR $WORKSPACE_NAME $RELATIVE_FILEPATH" } }"#).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(2100));
    app.keys("ofo<CR><Esc>");
    let last = app.text().lines().last().unwrap().to_owned();
    assert!(last.starts_with("20") && last.ends_with(" work a.cs"), "{last}");
}

#[test]
fn the_command_opens_their_file() {
    let (folder, mut app) = with(&[], "x\n");
    app.keys(":Snippets<CR>");
    let path = folder.0.join("snippets/c_sharp.json");
    assert_eq!(app.tabs.last().unwrap().path.as_deref(), Some(&*path));
    assert!(app.text().contains("\"prefix\": \"example\"") && !path.exists());
    app.keys(":w<CR>:e a.cs<CR>oexam");
    assert_eq!(menu(&app).unwrap().items[0].kind, "Snippet");
    app.keys("<Esc>:Snippets<CR>");
    assert_eq!(app.tabs.len(), 2);
    assert!(!app.tabs[1].modified);
}

#[test]
fn a_keymaps_function_can_put_one_in() {
    let folder = Folder::new();
    folder.file("a.txt", "a\n");
    std::fs::create_dir_all(folder.0.join("plugins")).unwrap();
    std::fs::write(folder.0.join("plugins/p.lua"), "keymap('i', ';s', function(ed) ed.snippet('(${1|one,two|})$0') end) local function f(ed) ed.snippet('f($1)') end command('Call', f) keymap('n', ';f', f)").unwrap();
    let mut app = App::new(&folder);
    app.send(Command::Plugins { disabled: vec![], programs: vec![], init: None });
    app.open(Path::new("a.txt"));
    app.keys("A;s");
    assert_eq!((app.text().as_str(), items(&app).as_str(), app.said().as_str()), ("a(one)", ">one two", ""));
    app.keys("<Down><Tab>!");
    assert_eq!(app.text(), "a(two)!");
    // Elsewhere than in an insertion it begins one.
    app.keys("<Esc>:Call<CR>x<Tab>y<Esc>");
    assert_eq!((app.text().as_str(), app.said().as_str()), ("a(two)f(x)y!", ""));
    app.keys("0qq;f1<Tab>2<Esc>q@q");
    assert_eq!((app.text().as_str(), app.said().as_str()), ("f(1)f(1)22a(two)f(x)y!", ""));
}
