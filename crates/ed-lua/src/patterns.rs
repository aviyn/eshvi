//! `string.find`, `match`, `gmatch` and `gsub`, which find what Lua's own do, but can be stopped.
//! (Nothing stops a built-in function while it runs, and one bad pattern can take hours.)

use std::cell::Cell;
use std::ops::Range;

use mlua::{IntoLuaMulti, Lua, LuaString as Text, MultiValue, Value};

use crate::sandbox::{late, wrong, Until, MEMORY};

/// After how many steps the time is looked at.
const STEPS: usize = 10_000;
/// How deep a pattern can go, and how many captures it can have, as in Lua's own.
const DEPTH: usize = 200;
const CAPTURES: usize = 32;

enum Fault {
    Wrong(String),
    Late,
}

fn fault<T>(what: impl Into<String>) -> Result<T, Fault> {
    Err(Fault::Wrong(what.into()))
}

/// Where a match ends, if there is one.
type End = Result<Option<usize>, Fault>;

#[derive(Clone, Copy)]
enum Capture {
    /// It started, and its end isn't there yet.
    Open(usize),
    Text(usize, usize),
    /// "()"
    Place(usize),
}

struct Search<'a> {
    text: &'a [u8],
    pattern: &'a [u8],
    captures: Vec<Capture>,
    depth: usize,
    steps: usize,
    until: &'a Until,
}

impl<'a> Search<'a> {
    fn new(text: &'a [u8], pattern: &'a [u8], until: &'a Until) -> Search<'a> {
        Search { text, pattern, captures: Vec::new(), depth: 0, steps: 0, until }
    }

    fn step(&mut self, steps: usize) -> Result<(), Fault> {
        self.steps += steps;
        if self.steps < STEPS {
            return Ok(());
        }
        self.steps = 0;
        if self.until.is_over() { Err(Fault::Late) } else { Ok(()) }
    }

    /// Match at `at`, and nowhere else.
    fn at(&mut self, at: usize) -> End {
        self.captures.clear();
        self.go(at, 0)
    }

    /// Match what is from `p` on in the pattern.
    fn go(&mut self, at: usize, p: usize) -> End {
        if self.depth == DEPTH {
            return fault("pattern too complex");
        }
        self.depth += 1;
        let end = self.go_on(at, p);
        self.depth -= 1;
        end
    }

    fn go_on(&mut self, mut at: usize, mut p: usize) -> End {
        let pattern = self.pattern;
        loop {
            self.step(1)?;
            let Some(first) = pattern.get(p) else { return Ok(Some(at)) };
            let next = pattern.get(p + 1).copied();
            match first {
                b'(' if next == Some(b')') => return self.open(Capture::Place(at), at, p + 2),
                b'(' => return self.open(Capture::Open(at), at, p + 1),
                b')' => return self.close(at, p + 1),
                b'$' if next.is_none() => return Ok((at == self.text.len()).then_some(at)),
                b'%' if next == Some(b'b') => {
                    let Some(end) = self.balanced(at, p + 2)? else { return Ok(None) };
                    (at, p) = (end, p + 4);
                    continue;
                }
                b'%' if next == Some(b'f') => {
                    p += 2;
                    if pattern.get(p) != Some(&b'[') {
                        return fault("missing '[' after '%f' in pattern");
                    }
                    let end = self.end_of_item(p)?;
                    let before = if at == 0 { 0 } else { self.text[at - 1] };
                    let after = self.text.get(at).copied().unwrap_or(0);
                    if in_set(before, &pattern[p..end]) || !in_set(after, &pattern[p..end]) {
                        return Ok(None);
                    }
                    p = end;
                    continue;
                }
                b'%' if next.is_some_and(|c| c.is_ascii_digit()) => {
                    let Some(end) = self.again(at, next.unwrap_or_default())? else { return Ok(None) };
                    (at, p) = (end, p + 2);
                    continue;
                }
                _ => {}
            }
            // One character, or several by what follows it.
            let end = self.end_of_item(p)?;
            let item = &pattern[p..end];
            match pattern.get(end) {
                Some(b'?') => {
                    if self.is(at, item)? {
                        if let Some(end) = self.go(at + 1, end + 1)? {
                            return Ok(Some(end));
                        }
                    }
                    p = end + 1;
                }
                Some(b'*') => return self.most(at, 0, item, end + 1),
                Some(b'+') => return self.most(at, 1, item, end + 1),
                Some(b'-') => return self.least(at, item, end + 1),
                _ if !self.is(at, item)? => return Ok(None),
                _ => (at, p) = (at + 1, end),
            }
        }
    }

    /// Where the item at `p` ends: a character, a class or a set.
    fn end_of_item(&self, mut p: usize) -> Result<usize, Fault> {
        let first = self.pattern[p];
        p += 1;
        match first {
            b'%' if p == self.pattern.len() => fault("malformed pattern (ends with '%')"),
            b'%' => Ok(p + 1),
            b'[' => {
                if self.pattern.get(p) == Some(&b'^') {
                    p += 1;
                }
                // (A "]" that comes first is one of the set.)
                loop {
                    let Some(c) = self.pattern.get(p) else { return fault("malformed pattern (missing ']')") };
                    p += if *c == b'%' && p + 1 < self.pattern.len() { 2 } else { 1 };
                    if self.pattern.get(p) == Some(&b']') {
                        return Ok(p + 1);
                    }
                }
            }
            _ => Ok(p),
        }
    }

    fn is(&mut self, at: usize, item: &[u8]) -> Result<bool, Fault> {
        self.step(item.len())?;
        let Some(c) = self.text.get(at).copied() else { return Ok(false) };
        Ok(match item[0] {
            b'.' => true,
            b'%' => in_class(c, item[1]),
            b'[' => in_set(c, item),
            other => other == c,
        })
    }

    /// As many of `item` as there are, but `min`, and then what is at `p`; or fewer of them.
    fn most(&mut self, at: usize, min: usize, item: &[u8], p: usize) -> End {
        let mut count = 0;
        while self.is(at + count, item)? {
            count += 1;
        }
        while count >= min {
            if let Some(end) = self.go(at + count, p)? {
                return Ok(Some(end));
            }
            if count == 0 {
                break;
            }
            count -= 1;
        }
        Ok(None)
    }

    fn least(&mut self, mut at: usize, item: &[u8], p: usize) -> End {
        loop {
            if let Some(end) = self.go(at, p)? {
                return Ok(Some(end));
            }
            if !self.is(at, item)? {
                return Ok(None);
            }
            at += 1;
        }
    }

    fn open(&mut self, capture: Capture, at: usize, p: usize) -> End {
        if self.captures.len() == CAPTURES {
            return fault("too many captures");
        }
        let before = self.captures.len();
        self.captures.push(capture);
        let end = self.go(at, p)?;
        if end.is_none() {
            self.captures.truncate(before);
        }
        Ok(end)
    }

    fn close(&mut self, at: usize, p: usize) -> End {
        let last = self.captures.iter().enumerate().rev().find_map(|(i, c)| if let Capture::Open(start) = c { Some((i, *start)) } else { None });
        let Some((index, start)) = last else { return fault("invalid pattern capture") };
        self.captures[index] = Capture::Text(start, at);
        let end = self.go(at, p)?;
        if end.is_none() {
            self.captures[index] = Capture::Open(start);
        }
        Ok(end)
    }

    /// "%bxy", with "xy" at `p`.
    fn balanced(&mut self, at: usize, p: usize) -> End {
        let &[open, close] = self.pattern.get(p..p + 2).unwrap_or_default() else { return fault("malformed pattern (missing arguments to '%b')") };
        if self.text.get(at) != Some(&open) {
            return Ok(None);
        }
        let mut inside = 1;
        for i in at + 1..self.text.len() {
            self.step(1)?;
            let c = self.text[i];
            if c == close {
                inside -= 1;
                if inside == 0 {
                    return Ok(Some(i + 1));
                }
            } else if c == open {
                inside += 1;
            }
        }
        Ok(None)
    }

    /// "%1": what was captured, once more.
    fn again(&mut self, at: usize, digit: u8) -> End {
        let index = usize::from(digit - b'0');
        match index.checked_sub(1).and_then(|i| self.captures.get(i)).copied() {
            None | Some(Capture::Open(_)) => fault(format!("invalid capture index %{index}")),
            Some(Capture::Place(_)) => Ok(None),
            Some(Capture::Text(start, end)) => {
                self.step(end - start)?;
                Ok(self.text[at..].starts_with(&self.text[start..end]).then_some(at + end - start))
            }
        }
    }

    /// A capture of the match `all`; without any, the first is all of it.
    fn capture(&self, lua: &Lua, index: usize, all: &Range<usize>) -> mlua::Result<Value> {
        let text = |range: Range<usize>| Ok(Value::String(lua.create_string(&self.text[range])?));
        match self.captures.get(index) {
            Some(Capture::Text(start, end)) => text(*start..*end),
            Some(Capture::Place(at)) => Ok(Value::Integer(*at as i64 + 1)),
            Some(Capture::Open(_)) => Err(wrong(lua, "unfinished capture")),
            None if index == 0 => text(all.clone()),
            None => Err(wrong(lua, &format!("invalid capture index %{}", index + 1))),
        }
    }

    fn captures(&self, lua: &Lua, all: &Range<usize>) -> mlua::Result<MultiValue> {
        (0..self.captures.len().max(1)).map(|i| self.capture(lua, i, all)).collect()
    }
}

/// Whether `c` is in the class that a letter stands for ("%a"), or is that character itself.
fn in_class(c: u8, class: u8) -> bool {
    let is = match class.to_ascii_lowercase() {
        b'a' => c.is_ascii_alphabetic(),
        b'c' => c.is_ascii_control(),
        b'd' => c.is_ascii_digit(),
        b'g' => c.is_ascii_graphic(),
        b'l' => c.is_ascii_lowercase(),
        b'p' => c.is_ascii_punctuation(),
        b's' => matches!(c, b' ' | b'\t'..=b'\r'),
        b'u' => c.is_ascii_uppercase(),
        b'w' => c.is_ascii_alphanumeric(),
        b'x' => c.is_ascii_hexdigit(),
        _ => return c == class,
    };
    is != class.is_ascii_uppercase()
}

/// The same for a set, from its "[" to its "]".
fn in_set(c: u8, set: &[u8]) -> bool {
    let set = &set[1..set.len() - 1];
    let (is, mut set) = match set {
        [b'^', rest @ ..] => (false, rest),
        _ => (true, set),
    };
    loop {
        let found;
        (found, set) = match set {
            [] => return !is,
            [b'%', class, rest @ ..] => (in_class(c, *class), rest),
            [from, b'-', to, rest @ ..] => ((*from..=*to).contains(&c), rest),
            [one, rest @ ..] => (c == *one, rest),
        };
        if found {
            return is;
        }
    }
}

/// What a function was called with.
struct Given<'a> {
    lua: &'a Lua,
    name: &'static str,
    values: MultiValue,
}

impl Given<'_> {
    fn bad<T>(&self, n: usize, wants: &str) -> mlua::Result<T> {
        let is = self.values.get(n - 1).map_or("no value", Value::type_name);
        Err(wrong(self.lua, &format!("bad argument #{n} to '{}' ({wants} expected, got {is})", self.name)))
    }

    fn value(&self, n: usize) -> Value {
        self.values.get(n - 1).cloned().unwrap_or(Value::Nil)
    }

    /// (A number is its text.)
    fn text(&self, n: usize) -> mlua::Result<Text> {
        match self.lua.coerce_string(self.value(n))? {
            Some(text) => Ok(text),
            None => self.bad(n, "string"),
        }
    }

    fn number(&self, n: usize, or: i64) -> mlua::Result<i64> {
        match self.value(n) {
            Value::Nil => Ok(or),
            value => match self.lua.coerce_integer(value)? {
                Some(number) => Ok(number),
                None => self.bad(n, "integer"),
            },
        }
    }

    /// Where to start in a text so long; from its end for less than 0.
    fn start(&self, n: usize, len: usize) -> mlua::Result<usize> {
        let at = self.number(n, 1)?;
        Ok(match usize::try_from(at) {
            Ok(at) => at.saturating_sub(1),
            Err(_) => len.saturating_sub(usize::try_from(at.unsigned_abs()).unwrap_or(usize::MAX)),
        })
    }

    fn failed(&self, fault: Fault) -> mlua::Error {
        match fault {
            Fault::Wrong(what) => wrong(self.lua, &what),
            Fault::Late => late(self.lua),
        }
    }
}

fn without_anchor(pattern: &[u8]) -> (bool, &[u8]) {
    match pattern {
        [b'^', rest @ ..] => (true, rest),
        _ => (false, pattern),
    }
}

/// `find`, or `match`.
fn look(given: &Given, until: &Until, finds: bool) -> mlua::Result<MultiValue> {
    let (text, pattern) = (given.text(1)?, given.text(2)?);
    let (text, pattern) = (&*text.as_bytes(), &*pattern.as_bytes());
    let nothing = || Value::Nil.into_lua_multi(given.lua);
    let mut at = given.start(3, text.len())?;
    if at > text.len() {
        return nothing();
    }
    let plain = |v: Value| !matches!(v, Value::Nil | Value::Boolean(false));
    if finds && (plain(given.value(4)) || !pattern.iter().any(|c| b"^$*+?.([%-".contains(c))) {
        return match memchr::memmem::find(&text[at..], pattern) {
            Some(found) => (at + found + 1, at + found + pattern.len()).into_lua_multi(given.lua),
            None => nothing(),
        };
    }
    let (anchored, pattern) = without_anchor(pattern);
    let mut search = Search::new(text, pattern, until);
    loop {
        if let Some(end) = search.at(at).map_err(|f| given.failed(f))? {
            if !finds {
                return search.captures(given.lua, &(at..end));
            }
            let mut found = if search.captures.is_empty() { MultiValue::new() } else { search.captures(given.lua, &(at..end))? };
            found.push_front(Value::Integer(end as i64));
            found.push_front(Value::Integer(at as i64 + 1));
            return Ok(found);
        }
        at += 1;
        if anchored || at > text.len() {
            return nothing();
        }
    }
}

fn gmatch(given: &Given, until: &Until) -> mlua::Result<Value> {
    let (text, pattern, until) = (given.text(1)?, given.text(2)?, until.clone());
    // Where to go on, and where the last one ended.
    let next = Cell::new((given.start(3, text.as_bytes().len())?, None));
    let more = given.lua.create_function(move |lua, _: MultiValue| {
        let (text, pattern) = (&*text.as_bytes(), &*pattern.as_bytes());
        let (from, last) = next.get();
        let mut search = Search::new(text, pattern, &until);
        for at in from..=text.len() {
            let end = search.at(at).map_err(|f| Given { lua, name: "gmatch", values: MultiValue::new() }.failed(f))?;
            if let Some(end) = end.filter(|e| Some(*e) != last) {
                next.set((end, Some(end)));
                return search.captures(lua, &(at..end));
            }
        }
        // (Asked again, it looks no more.)
        next.set((text.len() + 1, last));
        Value::Nil.into_lua_multi(lua)
    })?;
    Ok(Value::Function(more))
}

fn gsub(given: &Given, until: &Until) -> mlua::Result<(Text, i64)> {
    let lua = given.lua;
    let (whole, pattern, with) = (given.text(1)?, given.text(2)?, given.value(3));
    let (text, pattern) = (&*whole.as_bytes(), &*pattern.as_bytes());
    let most = given.number(4, text.len() as i64 + 1)?;
    let template = match &with {
        Value::String(_) | Value::Integer(_) | Value::Number(_) => Some(given.text(3)?),
        Value::Function(_) | Value::Table(_) => None,
        _ => return given.bad(3, "string/function/table"),
    };
    let (anchored, pattern) = without_anchor(pattern);
    let mut search = Search::new(text, pattern, until);
    let (mut out, mut changed, mut count) = (Vec::new(), false, 0);
    let (mut at, mut last) = (0, None);
    while count < most {
        let end = search.at(at).map_err(|f| given.failed(f))?;
        if let Some(end) = end.filter(|e| Some(*e) != last) {
            count += 1;
            let all = at..end;
            let value = match &with {
                Value::Function(f) => f.call::<Value>(search.captures(lua, &all)?)?,
                Value::Table(t) => t.get::<Value>(search.capture(lua, 0, &all)?)?,
                _ => Value::Nil,
            };
            match (&template, value) {
                (Some(template), _) => {
                    fill(&search, lua, &template.as_bytes(), &all, &mut out)?;
                    changed = true;
                }
                (None, Value::Nil | Value::Boolean(false)) => out.extend_from_slice(&text[all]),
                (None, value @ (Value::String(_) | Value::Integer(_) | Value::Number(_))) => {
                    out.extend_from_slice(&lua.coerce_string(value)?.expect("it is one").as_bytes());
                    changed = true;
                }
                (None, other) => return Err(wrong(lua, &format!("invalid replacement value (a {})", other.type_name()))),
            }
            // (This isn't in the memory that Lua counts yet.)
            if out.len() > MEMORY {
                return Err(mlua::Error::MemoryError("not enough memory".into()));
            }
            (at, last) = (end, Some(end));
        } else if at < text.len() {
            out.push(text[at]);
            at += 1;
        } else {
            break;
        }
        if anchored {
            break;
        }
    }
    if !changed {
        return Ok((whole.clone(), count));
    }
    out.extend_from_slice(&text[at..]);
    Ok((lua.create_string(&out)?, count))
}

/// Add the replacement `template` to `out`, with the captures in it.
fn fill(search: &Search, lua: &Lua, template: &[u8], all: &Range<usize>, out: &mut Vec<u8>) -> mlua::Result<()> {
    let mut rest = template.iter();
    while let Some(c) = rest.next() {
        match c {
            b'%' => match rest.next() {
                Some(b'%') => out.push(b'%'),
                Some(b'0') => out.extend_from_slice(&search.text[all.clone()]),
                Some(digit @ b'1'..=b'9') => {
                    let value = search.capture(lua, usize::from(digit - b'1'), all)?;
                    out.extend_from_slice(&lua.coerce_string(value)?.expect("a text or a number").as_bytes());
                }
                _ => return Err(wrong(lua, "invalid use of '%' in replacement string")),
            },
            c => out.push(*c),
        }
    }
    Ok(())
}

/// Put them, and two others that could go on for hours, in the place of Lua's own.
pub fn install(lua: &Lua, until: &Until) -> mlua::Result<()> {
    let string: mlua::Table = lua.globals().get("string")?;
    for (name, finds) in [("find", true), ("match", false)] {
        let until = until.clone();
        string.set(name, lua.create_function(move |lua, values| look(&Given { lua, name, values }, &until, finds))?)?;
    }
    let of = until.clone();
    string.set("gmatch", lua.create_function(move |lua, values| gmatch(&Given { lua, name: "gmatch", values }, &of))?)?;
    let of = until.clone();
    string.set("gsub", lua.create_function(move |lua, values| gsub(&Given { lua, name: "gsub", values }, &of))?)?;
    // (Nothing, very often: Lua counts to there. All else ends when the memory is full.)
    let own: mlua::Function = string.get("rep")?;
    string.set("rep", lua.create_function(move |lua, values| {
        let given = Given { lua, name: "rep", values };
        let empty = |n| given.text(n).map(|t| t.as_bytes().is_empty());
        if empty(1)? && (matches!(given.value(3), Value::Nil) || empty(3)?) {
            given.number(2, 0)?;
            return given.text(1);
        }
        own.call(given.values)
    })?)?;
    let table: mlua::Table = lua.globals().get("table")?;
    let own: mlua::Function = table.get("move")?;
    table.set("move", lua.create_function(move |lua, values| {
        let given = Given { lua, name: "move", values };
        if given.number(3, 0)?.saturating_sub(given.number(2, 0)?) > MEMORY as i64 {
            return Err(wrong(lua, "bad argument #3 to 'move' (too many elements to move)"));
        }
        own.call::<Value>(given.values)
    })?)
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;
    use crate::sandbox::Sandbox;

    /// All that the functions say of a text, a pattern and a replacement.
    const TRY: &str = r#"
        local text, pattern, with, from, most = ...
        local out = {}
        local function add(what, ok, ...)
            local values = table.pack(...)
            for i = 1, values.n do
                -- (An error: without its place, and Lua's stack.)
                local said = tostring(values[i])
                if not ok then said = said:gsub("\n.*", ""):gsub("^[^ ]*:%d+: ", ""):gsub("^runtime error: ", ""):gsub("^[^ ]*:%d+: ", "") end
                values[i] = (ok and (math.type(values[i]) or type(values[i])) or "error") .. " " .. said
            end
            out[#out + 1] = what .. " " .. tostring(ok) .. " " .. table.concat(values, "|")
        end
        add("find", pcall(string.find, text, pattern, from))
        add("plain", pcall(string.find, text, pattern, from, true))
        add("match", pcall(string.match, text, pattern, from))
        add("gmatch", pcall(function()
            local all = {}
            for a, b, c in string.gmatch(text, pattern, from) do all[#all + 1] = tostring(a) .. "," .. tostring(b) .. "," .. tostring(c) end
            return table.concat(all, ";")
        end))
        add("gsub", pcall(string.gsub, text, pattern, with, most))
        add("with a function", pcall(string.gsub, text, pattern, function(a, b) if a == "a" then return nil end return tostring(b) .. "!" end))
        add("with a table", pcall(string.gsub, text, pattern, { a = "x", ab = 7, b = false, [1] = "one" }))
        return table.concat(out, "\n")
    "#;

    fn said(lua: &Lua, args: (&[u8], &[u8], &[u8], i64, Option<i64>)) -> String {
        let text = |t: &[u8]| lua.create_string(t).unwrap();
        let (a, b, c, from, most) = args;
        let out: Text = lua.load(TRY).call((text(a), text(b), text(c), from, most)).unwrap();
        String::from_utf8_lossy(&out.as_bytes()).into_owned()
    }

    #[test]
    fn they_find_what_luas_own_do() {
        let own = Lua::new();
        let sandbox = Sandbox::new("test").unwrap();
        let mut seed = 0x2545_f491_4f6c_dd1d_u64;
        let mut below = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 20) as usize % n
        };
        let count = std::env::var("COUNT").ok().and_then(|c| c.parse().ok()).unwrap_or(10_000);
        let parts: [&str; 46] = [
            "a", "b", "a", "b", "A", "1", " ", "(", ")", "()", "(a", "b)", "(.", ".)", ".", ".-", ".*", "%a", "%s", "%d", "%W", "%w", "%p", "%u", "%x", "%%", "%", "%1", "%2", "%0", "%bab", "%b", "%f[%w]", "%f[%W]", "%f", "[ab]", "[^a]", "[a-c]",
            "[%a-]", "[]", "[^", "]", "*", "+", "-", "?",
        ];
        for i in 0..count {
            let text: Vec<u8> = (0..below(12)).map(|_| b"aabbAB1 .-\0\xc3]%"[below(14)]).collect();
            let mut pattern: String = (0..below(7)).map(|_| parts[below(parts.len())]).collect();
            if below(8) == 0 {
                pattern.insert(0, '^');
            }
            if below(8) == 0 {
                pattern.push('$');
            }
            let with: String = (0..below(4)).map(|_| ["x", "%0", "%1", "%2", "%%", "%", "-"][below(7)]).collect();
            let from = below(20) as i64 - 6;
            let most = (below(3) == 0).then(|| below(4) as i64 - 1);
            let args = (&*text, pattern.as_bytes(), with.as_bytes(), from, most);
            let ours = sandbox.run(Instant::now() + Duration::from_secs(5), |lua| Ok(said(lua, args))).unwrap();
            assert_eq!(ours, said(&own, args), "{i}: {:?} {pattern:?} {with:?} {from} {most:?}", String::from_utf8_lossy(&text));
        }
    }

    #[test]
    fn what_never_ends_is_stopped() {
        let sandbox = Sandbox::new("mine.lua").unwrap();
        for code in [
            "('a'):rep(40000):find(('.-'):rep(9) .. 'b')",
            "('a'):rep(40000):match(('a*'):rep(9) .. 'b')",
            "('('):rep(3000000):gsub('%b()', '')",
            "for _ in ('a'):rep(40000):gmatch(('a-'):rep(9) .. 'b') do end",
            "local s = ('a'):rep(3000000) for i = 1, 99 do s:find('(a*)%1b') end",
            "while true do pcall(string.find, ('a'):rep(40000), ('.-'):rep(9) .. 'b') end",
        ] {
            let start = Instant::now();
            let stopped = sandbox.run(start + Duration::from_millis(50), |_| sandbox.load(code.as_bytes())?.call::<()>(())).unwrap_err();
            assert_eq!(stopped.text, "mine.lua:1: it takes too long, and was stopped", "{code}");
            assert!(start.elapsed() < Duration::from_millis(400), "{code}: {:?}", start.elapsed());
        }
        let run = |code: &str| sandbox.run(Instant::now() + Duration::from_secs(5), |_| sandbox.load(code.as_bytes())?.call::<String>(()));
        assert_eq!(run("return (''):rep(1 << 60) .. ('ab'):rep(2, '-')").unwrap(), "ab-ab");
        assert_eq!(run("return table.concat(table.move({1, 2, 3}, 2, 3, 1))").unwrap(), "233");
        assert!(run("table.move({}, 1, 1 << 60, 2)").unwrap_err().text.contains("too many elements"));
        assert!(run("return ('a'):rep(1 << 20):gsub('', ('b'):rep(1 << 20))").unwrap_err().text.contains("too much memory"));
        assert_eq!(run("('a'):find()").unwrap_err().text, "mine.lua:1: bad argument #2 to 'find' (string expected, got no value)");
    }
}
