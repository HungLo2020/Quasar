//! Snippets with tab stops, as language servers and editors write them.
use std::collections::BTreeMap;
use std::ops::Range;

/// Text with tab stops: `stops[n]` lists the byte ranges of stop `n`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Expansion {
    pub text: String,
    pub stops: BTreeMap<usize, Vec<Range<usize>>>,
}

/// Expand a snippet body. `indent` follows every line break; a tab in the
/// body becomes one indentation `unit`.
pub fn expand_snippet(body: &str, indent: &str, unit: &str) -> Expansion {
    let chars: Vec<char> = body.chars().collect();
    // The first pass learns each stop's default text, so the second can
    // repeat it at bare mirrors (`$1` after `${1:x}`).
    let mut defaults = BTreeMap::new();
    for _ in 0..2 {
        let mut text = String::new();
        let mut stops: BTreeMap<usize, Vec<Range<usize>>> = BTreeMap::new();
        let mut parser = Parser {
            chars: &chars,
            i: 0,
            depth: 0,
            out: &mut text,
            stops: &mut stops,
            indent,
            unit,
            defaults: &defaults,
        };
        parser.parse(false);
        let learned: BTreeMap<usize, String> = stops
            .iter()
            .filter_map(|(n, ranges)| {
                let r = ranges.iter().find(|r| !r.is_empty())?;
                Some((*n, text[r.clone()].to_string()))
            })
            .collect();
        if learned == defaults {
            return Expansion { text, stops };
        }
        defaults = learned;
    }
    let mut text = String::new();
    let mut stops = BTreeMap::new();
    Parser {
        chars: &chars,
        i: 0,
        depth: 0,
        out: &mut text,
        stops: &mut stops,
        indent,
        unit,
        defaults: &defaults,
    }
    .parse(false);
    Expansion { text, stops }
}

/// Placeholders nest at most this deep; a snippet from a language server
/// is untrusted input.
const NESTING: usize = 16;
/// Expansions stop growing past this size.
const EXPANSION_LIMIT: usize = 256 * 1024;

struct Parser<'a> {
    chars: &'a [char],
    i: usize,
    depth: usize,
    out: &'a mut String,
    stops: &'a mut BTreeMap<usize, Vec<Range<usize>>>,
    indent: &'a str,
    unit: &'a str,
    defaults: &'a BTreeMap<usize, String>,
}
impl Parser<'_> {
    fn parse(&mut self, nested: bool) {
        while self.i < self.chars.len() {
            if self.out.len() > EXPANSION_LIMIT {
                self.i = self.chars.len();
                return;
            }
            let c = self.chars[self.i];
            match c {
                '\\' if self.i + 1 < self.chars.len() => {
                    self.out.push(self.chars[self.i + 1]);
                    self.i += 2;
                }
                '}' if nested => return,
                '\n' => {
                    self.out.push('\n');
                    self.out.push_str(self.indent);
                    self.i += 1;
                }
                '\t' => {
                    self.out.push_str(self.unit);
                    self.i += 1;
                }
                '$' => self.stop(),
                _ => {
                    self.out.push(c);
                    self.i += 1;
                }
            }
        }
    }
    fn stop(&mut self) {
        self.i += 1;
        let braced = self.chars.get(self.i) == Some(&'{');
        if braced {
            self.i += 1;
        }
        let digits: String = self.chars[self.i..]
            .iter()
            .take_while(|c| c.is_ascii_digit())
            .collect();
        if digits.is_empty() {
            self.out.push('$');
            if braced {
                self.out.push('{');
            }
            return;
        }
        self.i += digits.len();
        let number: usize = digits.parse().unwrap_or(0);
        let start = self.out.len();
        let mut placeholder = false;
        if braced {
            if self.chars.get(self.i) == Some(&':') {
                self.i += 1;
                placeholder = true;
                if self.depth < NESTING {
                    self.depth += 1;
                    self.parse(true);
                    self.depth -= 1;
                } else {
                    // Too deep: skip the rest of this placeholder.
                    let mut level = 1;
                    while self.i < self.chars.len() && level > 0 {
                        match self.chars[self.i] {
                            '{' => level += 1,
                            '}' => level -= 1,
                            _ => {}
                        }
                        if level > 0 {
                            self.i += 1;
                        }
                    }
                }
            }
            if self.chars.get(self.i) == Some(&'}') {
                self.i += 1;
            }
        }
        if !placeholder && let Some(default) = self.defaults.get(&number) {
            self.out.push_str(default);
        }
        self.stops
            .entry(number)
            .or_default()
            .push(start..self.out.len());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bodies_expand_with_stops_defaults_mirrors_and_indentation() {
        let e = expand_snippet("for ${1:i} in ${2:xs} {\n\t$1$0\n}", "  ", "    ");
        assert_eq!(e.text, "for i in xs {\n      i\n  }");
        assert_eq!(e.stops[&1], vec![4..5, 20..21]);
        assert_eq!(e.stops[&2], vec![9..11]);
        assert_eq!(e.stops[&0], vec![21..21]);
        let nested = expand_snippet("${1:a ${2:b}} \\$x", "", "\t");
        assert_eq!(nested.text, "a b $x");
        assert_eq!(nested.stops[&1], vec![0..3]);
        assert_eq!(nested.stops[&2], vec![2..3]);
    }

    #[test]
    fn hostile_snippets_stay_bounded() {
        let deep = "${1:".repeat(100_000) + &"}".repeat(100_000);
        assert!(expand_snippet(&deep, "", "    ").text.len() < 1000);
        let wide = "$1".repeat(10_000) + "${1:" + &"x".repeat(1000) + "}";
        assert!(expand_snippet(&wide, "", "    ").text.len() <= EXPANSION_LIMIT + 2000);
    }
}
