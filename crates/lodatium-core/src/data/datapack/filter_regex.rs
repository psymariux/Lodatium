//! Bounded Thompson NFA regex matcher for `pack.mcmeta` `filter.block` rules.
//!
//! Matches with Java `Pattern.asPredicate()` (`Matcher.find()`) semantics: unanchored
//! substring matching unless anchored with `^` or `$`.

use std::fmt;

const MAX_PATTERN_CHARS: usize = 4096;
const MAX_NFA_STATES: usize = 4096;
const MAX_QUANTIFIER_REPEAT: usize = 256;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FilterRegexError(pub String);

impl fmt::Display for FilterRegexError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for FilterRegexError {}

#[derive(Clone, Debug)]
enum CharMatcher {
    Any,
    Literal(char),
    Class {
        negated: bool,
        ranges: Vec<(char, char)>,
    },
    Digit(bool),
    Word(bool),
    Space(bool),
}

impl CharMatcher {
    fn matches(&self, ch: char) -> bool {
        match self {
            Self::Any => ch != '\n' && ch != '\r',
            Self::Literal(c) => *c == ch,
            Self::Class { negated, ranges } => {
                let hit = ranges.iter().any(|(lo, hi)| ch >= *lo && ch <= *hi);
                if *negated { !hit } else { hit }
            }
            Self::Digit(negated) => {
                let hit = ch.is_ascii_digit();
                if *negated { !hit } else { hit }
            }
            Self::Word(negated) => {
                let hit = ch.is_ascii_alphanumeric() || ch == '_';
                if *negated { !hit } else { hit }
            }
            Self::Space(negated) => {
                let hit = ch.is_ascii_whitespace();
                if *negated { !hit } else { hit }
            }
        }
    }
}

#[derive(Clone, Debug)]
enum Ast {
    Empty,
    AnchorStart,
    AnchorEnd,
    Atom(CharMatcher),
    Seq(Vec<Self>),
    Alt(Vec<Self>),
    Repeat {
        inner: Box<Self>,
        min: usize,
        max: Option<usize>,
    },
}

#[derive(Clone, Debug)]
enum State {
    Match,
    Split(usize, usize),
    Jump(usize),
    AnchorStart(usize),
    AnchorEnd(usize),
    Char(CharMatcher, usize),
}

/// Compiled linear-time regex for `pack.mcmeta` `filter.block` patterns.
#[derive(Clone, Debug)]
pub struct FilterRegex {
    pattern: String,
    start: usize,
    states: Vec<State>,
}

impl FilterRegex {
    pub fn compile(pattern: &str) -> Result<Self, FilterRegexError> {
        let chars: Vec<char> = pattern.chars().collect();
        if chars.len() > MAX_PATTERN_CHARS {
            return Err(FilterRegexError(format!(
                "filter regex exceeds {MAX_PATTERN_CHARS} characters"
            )));
        }
        let mut parser = Parser {
            chars: &chars,
            pos: 0,
        };
        let ast = parser.parse_alt()?;
        if parser.pos != chars.len() {
            return Err(FilterRegexError(format!(
                "unexpected '{}' at offset {} in filter regex '{pattern}'",
                chars[parser.pos], parser.pos
            )));
        }

        let mut compiler = Compiler { states: Vec::new() };
        let accept = compiler.push(State::Match)?;
        let start = compiler.compile(&ast, accept)?;

        Ok(Self {
            pattern: pattern.to_owned(),
            start,
            states: compiler.states,
        })
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.pattern
    }

    /// Returns true if the pattern matches anywhere in `input` (`Matcher.find()` semantics).
    #[must_use]
    pub fn is_match(&self, input: &str) -> bool {
        let chars: Vec<char> = input.chars().collect();
        let len = chars.len();
        let state_count = self.states.len();
        let mut current = Vec::with_capacity(state_count.min(64));
        let mut next = Vec::with_capacity(state_count.min(64));
        let mut seen = vec![0usize; state_count];
        let mut generation = 0usize;

        for start_idx in 0..=len {
            current.clear();
            generation += 1;
            self.add_state(
                self.start,
                start_idx == 0,
                start_idx == len,
                &mut current,
                &mut seen,
                generation,
            );
            if current
                .iter()
                .any(|&s| matches!(self.states[s], State::Match))
            {
                return true;
            }

            for (offset, &ch) in chars[start_idx..].iter().enumerate() {
                next.clear();
                generation += 1;
                let after_idx = start_idx + offset + 1;
                let at_end = after_idx == len;
                for &state_id in &current {
                    if let State::Char(matcher, target) = &self.states[state_id]
                        && matcher.matches(ch)
                    {
                        self.add_state(*target, false, at_end, &mut next, &mut seen, generation);
                    }
                }
                if next.iter().any(|&s| matches!(self.states[s], State::Match)) {
                    return true;
                }
                if next.is_empty() {
                    break;
                }
                std::mem::swap(&mut current, &mut next);
            }
        }
        false
    }

    fn add_state(
        &self,
        state: usize,
        at_start: bool,
        at_end: bool,
        out: &mut Vec<usize>,
        seen: &mut [usize],
        generation: usize,
    ) {
        let mut stack = vec![state];
        while let Some(id) = stack.pop() {
            if seen[id] == generation {
                continue;
            }
            seen[id] = generation;
            match self.states[id] {
                State::Split(a, b) => {
                    stack.push(b);
                    stack.push(a);
                }
                State::Jump(target) => {
                    stack.push(target);
                }
                State::AnchorStart(target) => {
                    if at_start {
                        stack.push(target);
                    }
                }
                State::AnchorEnd(target) => {
                    if at_end {
                        stack.push(target);
                    }
                }
                State::Match | State::Char(_, _) => {
                    out.push(id);
                }
            }
        }
    }
}

struct Parser<'a> {
    chars: &'a [char],
    pos: usize,
}

impl Parser<'_> {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn next_char(&mut self) -> Option<char> {
        let ch = self.peek()?;
        self.pos += 1;
        Some(ch)
    }

    fn parse_alt(&mut self) -> Result<Ast, FilterRegexError> {
        let mut branches = vec![self.parse_seq()?];
        while self.peek() == Some('|') {
            self.pos += 1;
            branches.push(self.parse_seq()?);
        }
        if branches.len() == 1 {
            Ok(branches.pop().unwrap_or(Ast::Empty))
        } else {
            Ok(Ast::Alt(branches))
        }
    }

    fn parse_seq(&mut self) -> Result<Ast, FilterRegexError> {
        let mut items = Vec::new();
        while let Some(ch) = self.peek() {
            if ch == '|' || ch == ')' {
                break;
            }
            let atom = self.parse_atom()?;
            let quantified = self.parse_quantifiers(atom)?;
            items.push(quantified);
        }
        match items.len() {
            0 => Ok(Ast::Empty),
            1 => Ok(items.pop().unwrap_or(Ast::Empty)),
            _ => Ok(Ast::Seq(items)),
        }
    }

    fn parse_atom(&mut self) -> Result<Ast, FilterRegexError> {
        let Some(ch) = self.next_char() else {
            return Err(FilterRegexError(
                "unexpected end of filter regex".to_owned(),
            ));
        };
        match ch {
            '^' => Ok(Ast::AnchorStart),
            '$' => Ok(Ast::AnchorEnd),
            '.' => Ok(Ast::Atom(CharMatcher::Any)),
            '(' => {
                if self.peek() == Some('?') {
                    self.pos += 1;
                    if self.peek() == Some(':') {
                        self.pos += 1;
                    } else {
                        return Err(FilterRegexError(
                            "unsupported group modifier in filter regex".to_owned(),
                        ));
                    }
                }
                let inner = self.parse_alt()?;
                if self.next_char() != Some(')') {
                    return Err(FilterRegexError("unclosed '(' in filter regex".to_owned()));
                }
                Ok(inner)
            }
            '[' => self.parse_char_class(),
            '\\' => self.parse_escape(),
            '*' | '+' | '?' => Err(FilterRegexError(format!(
                "dangling quantifier '{ch}' in filter regex"
            ))),
            literal => Ok(Ast::Atom(CharMatcher::Literal(literal))),
        }
    }

    fn parse_escape(&mut self) -> Result<Ast, FilterRegexError> {
        let Some(escaped) = self.next_char() else {
            return Err(FilterRegexError(
                "trailing backslash in filter regex".to_owned(),
            ));
        };
        let matcher = match escaped {
            'd' => CharMatcher::Digit(false),
            'D' => CharMatcher::Digit(true),
            'w' => CharMatcher::Word(false),
            'W' => CharMatcher::Word(true),
            's' => CharMatcher::Space(false),
            'S' => CharMatcher::Space(true),
            'n' => CharMatcher::Literal('\n'),
            'r' => CharMatcher::Literal('\r'),
            't' => CharMatcher::Literal('\t'),
            other => CharMatcher::Literal(other),
        };
        Ok(Ast::Atom(matcher))
    }

    fn parse_class_item(&mut self) -> Result<ClassItem, FilterRegexError> {
        let Some(ch) = self.next_char() else {
            return Err(FilterRegexError(
                "unclosed character class in filter regex".to_owned(),
            ));
        };
        if ch != '\\' {
            return Ok(ClassItem::Char(ch));
        }
        let Some(escaped) = self.next_char() else {
            return Err(FilterRegexError(
                "trailing backslash in character class".to_owned(),
            ));
        };
        match escaped {
            'd' => Ok(ClassItem::Ranges(vec![('0', '9')])),
            'w' => Ok(ClassItem::Ranges(vec![
                ('0', '9'),
                ('A', 'Z'),
                ('a', 'z'),
                ('_', '_'),
            ])),
            's' => Ok(ClassItem::Ranges(vec![
                (' ', ' '),
                ('\t', '\t'),
                ('\n', '\n'),
                ('\r', '\r'),
            ])),
            'n' => Ok(ClassItem::Char('\n')),
            'r' => Ok(ClassItem::Char('\r')),
            't' => Ok(ClassItem::Char('\t')),
            other => Ok(ClassItem::Char(other)),
        }
    }

    fn parse_char_class(&mut self) -> Result<Ast, FilterRegexError> {
        let negated = if self.peek() == Some('^') {
            self.pos += 1;
            true
        } else {
            false
        };
        let mut ranges = Vec::new();
        let mut first = true;
        while let Some(ch) = self.peek() {
            if ch == ']' && !first {
                self.pos += 1;
                return Ok(Ast::Atom(CharMatcher::Class { negated, ranges }));
            }
            first = false;
            match self.parse_class_item()? {
                ClassItem::Ranges(r) => ranges.extend(r),
                ClassItem::Char(lo) => {
                    if self.peek() == Some('-') && self.chars.get(self.pos + 1) != Some(&']') {
                        self.pos += 1;
                        let ClassItem::Char(hi) = self.parse_class_item()? else {
                            return Err(FilterRegexError(
                                "invalid range in character class".to_owned(),
                            ));
                        };
                        if lo > hi {
                            return Err(FilterRegexError(format!(
                                "reversed character range '{lo}-{hi}'"
                            )));
                        }
                        ranges.push((lo, hi));
                    } else {
                        ranges.push((lo, lo));
                    }
                }
            }
        }
        Err(FilterRegexError(
            "unclosed character class '[' in filter regex".to_owned(),
        ))
    }

    fn parse_quantifiers(&mut self, mut atom: Ast) -> Result<Ast, FilterRegexError> {
        loop {
            match self.peek() {
                Some('*') => {
                    self.pos += 1;
                    self.skip_lazy_modifier();
                    atom = Ast::Repeat {
                        inner: Box::new(atom),
                        min: 0,
                        max: None,
                    };
                }
                Some('+') => {
                    self.pos += 1;
                    self.skip_lazy_modifier();
                    atom = Ast::Repeat {
                        inner: Box::new(atom),
                        min: 1,
                        max: None,
                    };
                }
                Some('?') => {
                    self.pos += 1;
                    self.skip_lazy_modifier();
                    atom = Ast::Repeat {
                        inner: Box::new(atom),
                        min: 0,
                        max: Some(1),
                    };
                }
                Some('{') => {
                    let saved = self.pos;
                    if let Some((min, max)) = self.try_parse_brace_quantifier()? {
                        self.skip_lazy_modifier();
                        atom = Ast::Repeat {
                            inner: Box::new(atom),
                            min,
                            max,
                        };
                    } else {
                        self.pos = saved;
                        break;
                    }
                }
                _ => break,
            }
        }
        Ok(atom)
    }

    fn skip_lazy_modifier(&mut self) {
        if matches!(self.peek(), Some('?' | '+')) {
            self.pos += 1;
        }
    }

    fn try_parse_brace_quantifier(
        &mut self,
    ) -> Result<Option<(usize, Option<usize>)>, FilterRegexError> {
        self.pos += 1; // consume '{'
        let Some(min) = self.parse_usize() else {
            return Ok(None);
        };
        if min > MAX_QUANTIFIER_REPEAT {
            return Err(FilterRegexError(format!(
                "quantifier bound {min} exceeds limit {MAX_QUANTIFIER_REPEAT}"
            )));
        }
        match self.peek() {
            Some('}') => {
                self.pos += 1;
                Ok(Some((min, Some(min))))
            }
            Some(',') => {
                self.pos += 1;
                if self.peek() == Some('}') {
                    self.pos += 1;
                    Ok(Some((min, None)))
                } else if let Some(max) = self.parse_usize()
                    && self.peek() == Some('}')
                {
                    self.pos += 1;
                    if max > MAX_QUANTIFIER_REPEAT {
                        return Err(FilterRegexError(format!(
                            "quantifier bound {max} exceeds limit {MAX_QUANTIFIER_REPEAT}"
                        )));
                    }
                    if max < min {
                        return Err(FilterRegexError(format!(
                            "invalid quantifier range {{{min},{max}}}"
                        )));
                    }
                    Ok(Some((min, Some(max))))
                } else {
                    Ok(None)
                }
            }
            _ => Ok(None),
        }
    }

    fn parse_usize(&mut self) -> Option<usize> {
        let start = self.pos;
        let mut value = 0usize;
        while let Some(ch) = self.peek() {
            if let Some(digit) = ch.to_digit(10) {
                value = value.saturating_mul(10).saturating_add(digit as usize);
                self.pos += 1;
            } else {
                break;
            }
        }
        if self.pos == start { None } else { Some(value) }
    }
}

enum ClassItem {
    Char(char),
    Ranges(Vec<(char, char)>),
}

struct Compiler {
    states: Vec<State>,
}

impl Compiler {
    fn push(&mut self, state: State) -> Result<usize, FilterRegexError> {
        if self.states.len() >= MAX_NFA_STATES {
            return Err(FilterRegexError(format!(
                "compiled filter regex exceeds {MAX_NFA_STATES} NFA states"
            )));
        }
        let id = self.states.len();
        self.states.push(state);
        Ok(id)
    }

    fn compile(&mut self, ast: &Ast, next: usize) -> Result<usize, FilterRegexError> {
        match ast {
            Ast::Empty => Ok(next),
            Ast::AnchorStart => self.push(State::AnchorStart(next)),
            Ast::AnchorEnd => self.push(State::AnchorEnd(next)),
            Ast::Atom(matcher) => self.push(State::Char(matcher.clone(), next)),
            Ast::Seq(items) => {
                let mut cur = next;
                for item in items.iter().rev() {
                    cur = self.compile(item, cur)?;
                }
                Ok(cur)
            }
            Ast::Alt(branches) => {
                let mut iter = branches.iter().rev();
                let Some(last) = iter.next() else {
                    return Ok(next);
                };
                let mut cur = self.compile(last, next)?;
                for branch in iter {
                    let left = self.compile(branch, next)?;
                    cur = self.push(State::Split(left, cur))?;
                }
                Ok(cur)
            }
            Ast::Repeat { inner, min, max } => {
                let mut cur = match max {
                    None => {
                        // Zero-or-more tail: split -> body -> back to split | next
                        let split = self.push(State::Jump(next))?;
                        let body = self.compile(inner, split)?;
                        self.states[split] = State::Split(body, next);
                        split
                    }
                    Some(max_count) => {
                        let optional = max_count.saturating_sub(*min);
                        let mut tail = next;
                        for _ in 0..optional {
                            let body = self.compile(inner, tail)?;
                            tail = self.push(State::Split(body, tail))?;
                        }
                        tail
                    }
                };
                for _ in 0..*min {
                    cur = self.compile(inner, cur)?;
                }
                Ok(cur)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::FilterRegex;

    #[test]
    fn matches_vanilla_filter_patterns() {
        let recipes = FilterRegex::compile(r"^recipe/.*").expect("compile");
        assert!(recipes.is_match("recipe/chest.json"));
        assert!(!recipes.is_match("loot_table/recipe/chest.json"));

        let unanchored = FilterRegex::compile(r"advancement/.*\.json$").expect("compile");
        assert!(unanchored.is_match("advancement/story/root.json"));
        assert!(!unanchored.is_match("advancement/story/root.json.bak"));

        let alt =
            FilterRegex::compile(r"^(recipe|advancement)/(wood|stone)_.*\.json$").expect("compile");
        assert!(alt.is_match("recipe/wood_pickaxe.json"));
        assert!(alt.is_match("advancement/stone_age.json"));
        assert!(!alt.is_match("loot_table/wood_pickaxe.json"));

        let quant = FilterRegex::compile(r"^a{2,3}b+$").expect("compile");
        assert!(!quant.is_match("ab"));
        assert!(quant.is_match("aab"));
        assert!(quant.is_match("aaabbb"));
        assert!(!quant.is_match("aaaab"));
    }

    #[test]
    fn rejects_invalid_patterns() {
        assert!(FilterRegex::compile("(unclosed").is_err());
        assert!(FilterRegex::compile("[z-a]").is_err());
        assert!(FilterRegex::compile("*bad").is_err());
    }
}
