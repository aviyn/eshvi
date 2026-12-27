//! What can be folded in each language, and that it stays right while the text is edited.

use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use ed_syntax::{Languages, Live, Rope};

fn folds(language: &str, text: &str) -> Vec<(u32, u32, bool)> {
    let nowhere = std::env::temp_dir().join("ed-syntax-has-nothing-here");
    let mut live = Live::new(Arc::new(Languages::new(nowhere.clone(), nowhere)), language, Rope::from_str(text));
    let go_on = AtomicBool::new(false);
    assert_eq!(live.folds(&go_on), None);
    live.colors(&[], &go_on).unwrap();
    let folds = live.folds(&go_on).unwrap();
    assert_eq!(live.folds(&go_on), None);
    folds.into_iter().map(|f| (f.first + 1, f.last + 1, f.closes)).collect()
}

/// `text` has `>` at the start of each line that others belong to, with the last of them (and
/// `}` if that only ends it): `>5} fn main() {`.
#[track_caller]
fn check(language: &str, text: &str) {
    let mut expected = Vec::new();
    let mut plain = String::new();
    for (i, line) in text.lines().enumerate() {
        let (sign, line) = line.split_at(line.len().min(4));
        if let Some(sign) = sign.trim().strip_prefix('>') {
            expected.push((i as u32 + 1, sign.trim_end_matches('}').parse().unwrap(), sign.ends_with('}')));
        }
        plain += line;
        plain.push('\n');
    }
    assert_eq!(folds(language, &plain), expected, "{language}");
}

#[test]
fn rust() {
    check(
        "rust",
        "\
    use a::b;
>3  // One comment
    // over two lines.

    #[test]
>27}fn one(
        a: u32,
>27}) -> u32 {
>11     if a {
            b();
            c();
>14}    } else if b {
            // d
        }
>17}    let c = d(|x| {
            x
        });
>21}    match c {
            1 => 2,
            _ => 3,
        }
        x.map(1); // no
>25     y
            .map()
            .collect();
        z
    }

>31 /* A long
       one
     */
>33}struct A {
    }
",
    );
}

#[test]
fn c() {
    check(
        "c",
        "\
>5} #ifndef A
    #define A
    int a;
    int b;
    #endif
>9} int main()
>9} {
        return 0;
    }
>12}if (a)
>12}{
    }
>16}else
>16}{
        b();
    }
>18 do {
        c();
    } while (d);
",
    );
}

#[test]
fn python() {
    check(
        "python",
        "\
    import a
>7  def f(x):
>4      if x:
            return 1
        # more

        return 2

>10 try:
        a()
>12 except B:
        c()
>14 finally:
        d()
    @e
>19 class F:
        g = 1
>19     def h(self):
            pass
",
    );
}

#[test]
fn javascript_json_and_lua() {
    check(
        "javascript",
        "\
>5} export function a() {
>4}   return new Promise((b) => {
        c(b);
      });
    }
>8} const d = [
      1,
    ];
>10 if (a) {
      b();
>12 } else if (c) {
      d();
>15}} else {
      e();
    }
",
    );
    check("json", ">4} {\n>3    \"a\": [\n        1],\n    }\n");
    check(
        "lua",
        "\
>7} local function a()
>3    if b then
        c()
>5    else
        d()
      end
    end
",
    );
}
