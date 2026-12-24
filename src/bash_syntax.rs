//! Coloration syntaxique bash des macros, dans l'éditeur et l'aperçu.
//!
//! Analyse volontairement approchée : elle couvre l'essentiel de bash
//! (chaînes, variables, mots-clés, heredocs, substitutions) sans jamais échouer
//! sur un texte incomplet, puisqu'il est analysé pendant la frappe.
//!
//! Un heredoc dont le contenu commence par `#!…sh` est coloré comme un script :
//! c'est ainsi que les macros écrivent un fichier avant de l'exécuter.

use std::ops::Range;

use eframe::egui::{Color32, FontId, TextFormat, text::LayoutJob};

use crate::{session, theme};

/// Imbrication maximale des `$(…)` et heredocs ; au-delà, le texte reste sans couleur.
const MAX_DEPTH: usize = 40;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Text,
    Comment,
    String,
    Variable,
    Keyword,
    Command,
    Option,
    Operator,
    Number,
    /// Paramètre de macro : `{{nom}}` ou `{{nom=défaut}}`.
    Param,
}

/// Découpe `text` en morceaux contigus, chacun d'une seule nature.
pub fn highlight(text: &str) -> Vec<(Range<usize>, Kind)> {
    // Les paramètres sont masqués pendant l'analyse : une apostrophe dans une
    // valeur par défaut n'ouvre pas de chaîne.
    let params = session::placeholders(text);
    let mut bytes = text.as_bytes().to_vec();
    for (range, _) in &params {
        bytes[range.clone()].fill(b'x');
    }
    let mut scanner = Scanner { b: &bytes, kinds: vec![Kind::Text; bytes.len()], depth: 0 };
    scanner.code(0, bytes.len(), None, false);
    let mut kinds = scanner.kinds;
    for (range, _) in &params {
        kinds[range.clone()].fill(Kind::Param);
    }

    let mut spans: Vec<(Range<usize>, Kind)> = Vec::new();
    for (i, c) in text.char_indices() {
        let end = i + c.len_utf8();
        match spans.last_mut() {
            Some((range, kind)) if *kind == kinds[i] => range.end = end,
            _ => spans.push((i..end, kinds[i])),
        }
    }
    spans
}

/// Texte coloré aux couleurs du thème courant, coupé à `wrap_width`.
pub fn layout_job(text: &str, font: &FontId, wrap_width: f32) -> LayoutJob {
    let palette = theme::p();
    let mut job = LayoutJob::default();
    job.wrap.max_width = wrap_width;
    for (range, kind) in highlight(text) {
        let mut format = TextFormat::simple(font.clone(), color(&palette, kind));
        if kind == Kind::Param {
            format.background = palette.accent_soft;
        }
        job.append(&text[range], 0.0, format);
    }
    if text.is_empty() {
        // Garde la hauteur de ligne (et donc du curseur) d'un champ vide.
        job.append("", 0.0, TextFormat::simple(font.clone(), palette.text));
    }
    job
}

fn color(palette: &theme::Palette, kind: Kind) -> Color32 {
    // Teintes vives sur fond sombre, foncées sur fond clair.
    let ansi = |index: usize| palette.ansi[if palette.dark { index + 8 } else { index }];
    match kind {
        Kind::Text | Kind::Param => palette.text,
        Kind::Comment => palette.text_dim,
        Kind::String => ansi(2),
        Kind::Variable => ansi(6),
        Kind::Keyword => ansi(5),
        Kind::Command => ansi(4),
        Kind::Option | Kind::Number => ansi(3),
        Kind::Operator => ansi(1),
    }
}

/// Heredoc annoncé sur la ligne courante, dont le contenu suit.
struct Heredoc {
    delimiter: Vec<u8>,
    /// Délimiteur entre guillemets : pas de variables dans le contenu.
    quoted: bool,
    /// `<<-` : tabulations ignorées devant le délimiteur final.
    strip_tabs: bool,
}

struct Scanner<'a> {
    b: &'a [u8],
    /// Nature de chaque octet.
    kinds: Vec<Kind>,
    depth: usize,
}

impl Scanner<'_> {
    fn paint(&mut self, range: Range<usize>, kind: Kind) {
        self.kinds[range].fill(kind);
    }

    fn line_end(&self, i: usize, end: usize) -> usize {
        self.b[i..end].iter().position(|&c| c == b'\n').map_or(end, |n| i + n)
    }

    /// Analyse des commandes jusqu'à `end`, ou jusqu'au `stop` (`)` ou `` ` ``)
    /// qui ferme la substitution ; renvoie la position atteinte.
    /// `array` : contenu de `nom=(…)`, sans commandes.
    fn code(&mut self, mut i: usize, end: usize, stop: Option<u8>, array: bool) -> usize {
        if self.depth >= MAX_DEPTH {
            return end;
        }
        self.depth += 1;
        let mut heredocs: Vec<Heredoc> = Vec::new();
        // Le prochain mot est une commande.
        let mut command = true;
        // Le prochain mot est la cible d'une redirection.
        let mut redirect = false;
        // Entre `[[` et `]]`.
        let mut test = false;
        // Après `for`, `select` ou `case` : `in` est un mot-clé.
        let mut expect_in = false;
        let mut case_word = false;
        // `case` ouverts, et attente d'un motif (`motif)`).
        let mut cases = 0usize;
        let mut pattern = false;
        let mut parens = 0usize;

        while i < end {
            let c = self.b[i];
            match c {
                b'\n' => {
                    i += 1;
                    for heredoc in std::mem::take(&mut heredocs) {
                        i = self.heredoc_body(i, end, &heredoc);
                    }
                    (command, redirect) = (true, false);
                    continue;
                }
                b' ' | b'\t' | b'\r' => {
                    i += 1;
                    continue;
                }
                b'\\' if self.b[..end].get(i + 1) == Some(&b'\n') => {
                    self.paint(i..i + 1, Kind::Operator);
                    i += 2;
                    continue;
                }
                b'#' => {
                    let stop = self.line_end(i, end);
                    self.paint(i..stop, Kind::Comment);
                    i = stop;
                    continue;
                }
                b'`' if stop == Some(b'`') => break,
                b')' if pattern => {
                    self.paint(i..i + 1, Kind::Operator);
                    (pattern, command) = (false, true);
                    i += 1;
                    continue;
                }
                b')' => {
                    if parens == 0 && stop == Some(b')') {
                        break;
                    }
                    parens = parens.saturating_sub(1);
                    self.paint(i..i + 1, Kind::Operator);
                    command = true;
                    i += 1;
                    continue;
                }
                b'(' => {
                    if let Some(after) = self.arithmetic(i, end) {
                        command = false;
                        i = after;
                        continue;
                    }
                    if !pattern {
                        parens += 1;
                    }
                    self.paint(i..i + 1, Kind::Operator);
                    (command, redirect) = (true, false);
                    i += 1;
                    continue;
                }
                b'&' if self.b[..end].get(i + 1) == Some(&b'>') => {
                    self.paint(i..i + 1, Kind::Operator);
                    i += 1;
                    continue;
                }
                b';' | b'&' | b'|' => {
                    if cases > 0 && self.b[i..end].starts_with(b";;") {
                        pattern = true;
                    }
                    self.paint(i..i + 1, Kind::Operator);
                    (command, redirect) = (true, false);
                    i += 1;
                    continue;
                }
                b'<' | b'>' => {
                    let start = i;
                    let rest = &self.b[i..end];
                    if rest.starts_with(b"<<") && !rest.starts_with(b"<<<") {
                        i = self.heredoc_start(i, end, &mut heredocs);
                        continue;
                    }
                    while i < end && matches!(self.b[i], b'<' | b'>' | b'&' | b'|') {
                        i += 1;
                    }
                    self.paint(start..i, Kind::Operator);
                    redirect = !test;
                    continue;
                }
                _ => {}
            }

            // Mot : sa nature dépend de son début, sans guillemets ni variable.
            let start = i;
            let mut simple = i;
            while simple < end && !is_meta(self.b[simple]) && !matches!(self.b[simple], b'\'' | b'"' | b'$' | b'`' | b'\\')
            {
                simple += 1;
            }
            let word = &self.b[start..simple];
            let whole = simple == end || is_meta(self.b[simple]) || (stop == Some(b'`') && self.b[simple] == b'`');
            let digits = whole && !word.is_empty() && word.iter().all(u8::is_ascii_digit);

            // Descripteur de `2>` : fait partie de la redirection.
            if digits && simple < end && matches!(self.b[simple], b'<' | b'>') {
                self.paint(start..simple, Kind::Operator);
                i = simple;
                continue;
            }
            if redirect {
                redirect = false;
                i = self.word(start, end, stop, if digits { Kind::Number } else { Kind::Text });
                continue;
            }
            if expect_in && whole && word == b"in" {
                self.paint(start..simple, Kind::Keyword);
                if case_word {
                    cases += 1;
                    pattern = true;
                }
                (expect_in, case_word, command) = (false, false, false);
                i = simple;
                continue;
            }
            if whole && word == b"esac" && cases > 0 && (pattern || command) {
                self.paint(start..simple, Kind::Keyword);
                cases -= 1;
                (pattern, command) = (false, false);
                i = simple;
                continue;
            }
            if test && whole && word == b"]]" {
                self.paint(start..simple, Kind::Keyword);
                (test, command) = (false, false);
                i = simple;
                continue;
            }

            if command && !array && !test && !pattern {
                if let Some(name_end) = assignment(word) {
                    let equals = start + word.iter().position(|&c| c == b'=').unwrap_or(name_end) + 1;
                    self.paint(start..start + name_end, Kind::Variable);
                    self.paint(start + name_end..equals, Kind::Operator);
                    if equals < end && self.b[equals] == b'(' {
                        self.paint(equals..equals + 1, Kind::Operator);
                        i = self.code(equals + 1, end, Some(b')'), true);
                        if i < end && self.b[i] == b')' {
                            self.paint(i..i + 1, Kind::Operator);
                            i += 1;
                        }
                    } else {
                        i = self.word(equals, end, stop, Kind::Text);
                    }
                    continue;
                }
                if whole && is_keyword(word) {
                    self.paint(start..simple, Kind::Keyword);
                    match word {
                        b"for" | b"select" | b"case" => {
                            (expect_in, case_word, command) = (true, word == b"case", false);
                        }
                        b"[[" => (test, command) = (true, false),
                        b"function" | b"fi" | b"done" | b"esac" | b"}" => command = false,
                        _ => {}
                    }
                    i = simple;
                    continue;
                }
            }

            let option = word.len() > 1 && matches!(word[0], b'-' | b'+') && !word[1].is_ascii_digit();
            let kind = if option {
                Kind::Option
            } else if digits {
                Kind::Number
            } else if command && !array && !test && !pattern {
                // `sudo`, `exec`… sont suivis d'une autre commande.
                command = whole && matches!(word, b"sudo" | b"exec" | b"command" | b"builtin" | b"nohup" | b"xargs");
                Kind::Command
            } else {
                Kind::Text
            };
            i = self.word(start, end, stop, kind);
        }
        self.depth -= 1;
        i
    }

    /// Un mot, jusqu'au prochain séparateur : `base` pour le texte nu, avec ses
    /// chaînes et variables. Avance toujours, sauf devant un séparateur.
    fn word(&mut self, mut i: usize, end: usize, stop: Option<u8>, base: Kind) -> usize {
        while i < end && !is_meta(self.b[i]) {
            i = match self.b[i] {
                b'\\' => {
                    let after = (i + 2).min(end);
                    self.paint(i..after, base);
                    after
                }
                b'\'' => self.single_quoted(i, end, false),
                b'"' => self.double_quoted(i, end),
                b'`' if stop == Some(b'`') => break,
                b'`' => self.backticks(i, end),
                b'$' => self.dollar(i, end, base, true),
                _ => {
                    self.paint(i..i + 1, base);
                    i + 1
                }
            };
        }
        i
    }

    /// `'…'`, ou `$'…'` où `\'` n'est pas fermant (`escapes`).
    fn single_quoted(&mut self, start: usize, end: usize, escapes: bool) -> usize {
        let mut i = start + 1;
        while i < end && self.b[i] != b'\'' {
            i += if escapes && self.b[i] == b'\\' { 2 } else { 1 };
        }
        let after = (i + 1).min(end);
        self.paint(start..after, Kind::String);
        after
    }

    fn double_quoted(&mut self, start: usize, end: usize) -> usize {
        self.paint(start..start + 1, Kind::String);
        let after = self.expansions(start + 1, end, true);
        if after < end {
            self.paint(after..after + 1, Kind::String);
        }
        (after + 1).min(end)
    }

    /// Texte de chaîne avec variables et substitutions, jusqu'au guillemet
    /// fermant (`quoted`) ou jusqu'à `end` (contenu de heredoc).
    fn expansions(&mut self, mut i: usize, end: usize, quoted: bool) -> usize {
        while i < end {
            i = match self.b[i] {
                b'"' if quoted => break,
                b'\\' => {
                    let after = (i + 2).min(end);
                    self.paint(i..after, Kind::String);
                    after
                }
                b'`' => self.backticks(i, end),
                b'$' => self.dollar(i, end, Kind::String, false),
                _ => {
                    self.paint(i..i + 1, Kind::String);
                    i + 1
                }
            };
        }
        i
    }

    fn backticks(&mut self, start: usize, end: usize) -> usize {
        self.paint(start..start + 1, Kind::Operator);
        let after = self.code(start + 1, end, Some(b'`'), false);
        if after < end {
            self.paint(after..after + 1, Kind::Operator);
        }
        (after + 1).min(end)
    }

    /// Tout ce qui commence par `$`. `strings` : `$'…'` est reconnu (hors guillemets).
    fn dollar(&mut self, start: usize, end: usize, base: Kind, strings: bool) -> usize {
        let next = start + 1;
        let after = match self.b[..end].get(next) {
            Some(b'(') => {
                if let Some(after) = self.arithmetic(next, end) {
                    self.paint(start..next, Kind::Operator);
                    return after;
                }
                self.paint(start..next + 1, Kind::Operator);
                let close = self.code(next + 1, end, Some(b')'), false);
                if close < end {
                    self.paint(close..close + 1, Kind::Operator);
                }
                return (close + 1).min(end);
            }
            Some(b'\'') if strings => {
                self.paint(start..next, Kind::String);
                return self.single_quoted(next, end, true);
            }
            Some(b'{') => {
                // Jusqu'à l'accolade fermante, au plus loin la fin de la ligne.
                let line = self.line_end(next, end);
                let mut i = next;
                let mut braces = 0usize;
                while i < line {
                    match self.b[i] {
                        b'\\' => i += 1,
                        b'{' => braces += 1,
                        b'}' => braces -= 1,
                        _ => {}
                    }
                    i += 1;
                    if braces == 0 {
                        break;
                    }
                }
                i.min(line)
            }
            Some(c) if c.is_ascii_alphabetic() || *c == b'_' => {
                next + self.b[next..end].iter().take_while(|c| is_name(**c)).count()
            }
            Some(c) if c.is_ascii_digit() || b"@*#?$!-".contains(c) => next + 1,
            _ => {
                self.paint(start..next, base);
                return next;
            }
        };
        self.paint(start..after, Kind::Variable);
        after
    }

    /// `((…))` à partir de `start`, sur une seule ligne ; `None` si ce n'en est pas.
    fn arithmetic(&mut self, start: usize, end: usize) -> Option<usize> {
        if !self.b[start..end].starts_with(b"((") {
            return None;
        }
        let line = self.line_end(start, end);
        let mut depth = 0usize;
        let mut close = None;
        for i in start..line {
            match self.b[i] {
                b'(' => depth += 1,
                b')' => depth -= 1,
                _ => {}
            }
            // La dernière parenthèse doit suivre celle du second niveau.
            if depth == 1 && self.b[i] == b')' && self.b[..line].get(i + 1) != Some(&b')') {
                return None;
            }
            if depth == 0 {
                close = Some(i + 1);
                break;
            }
        }
        let close = close?;
        let mut i = start;
        while i < close {
            let c = self.b[i];
            let run = self.b[i..close].iter().take_while(|c| is_name(**c)).count();
            let (len, kind) = match c {
                _ if c.is_ascii_digit() => (run, Kind::Number),
                _ if run > 0 => (run, Kind::Variable),
                b'$' => (1, Kind::Variable),
                _ if c.is_ascii_punctuation() => (1, Kind::Operator),
                _ => (1, Kind::Text),
            };
            self.paint(i..i + len, kind);
            i += len;
        }
        Some(close)
    }

    /// `<<FIN`, `<<-FIN`, `<<'FIN'` : note le délimiteur, le contenu vient à la ligne suivante.
    fn heredoc_start(&mut self, start: usize, end: usize, heredocs: &mut Vec<Heredoc>) -> usize {
        let mut i = start + 2;
        let strip_tabs = self.b[..end].get(i) == Some(&b'-');
        if strip_tabs {
            i += 1;
        }
        self.paint(start..i, Kind::Operator);
        while i < end && matches!(self.b[i], b' ' | b'\t') {
            i += 1;
        }
        let word = i;
        let mut delimiter = Vec::new();
        let mut quote = None;
        let mut quoted = false;
        while i < end && self.b[i] != b'\n' {
            let c = self.b[i];
            match quote {
                Some(q) if c == q => quote = None,
                Some(_) => delimiter.push(c),
                None if is_meta(c) => break,
                None if matches!(c, b'\'' | b'"') => (quote, quoted) = (Some(c), true),
                None if c == b'\\' => quoted = true,
                None => delimiter.push(c),
            }
            i += 1;
        }
        self.paint(word..i, Kind::Keyword);
        if i > word {
            heredocs.push(Heredoc { delimiter, quoted, strip_tabs });
        }
        i
    }

    /// Contenu d'un heredoc, délimiteur final compris.
    fn heredoc_body(&mut self, start: usize, end: usize, heredoc: &Heredoc) -> usize {
        let mut line = start;
        let (mut body_end, mut after) = (end, end);
        while line < end {
            let line_end = self.line_end(line, end);
            let mut text = self.b[line..line_end].trim_ascii_end();
            if heredoc.strip_tabs {
                while let [b'\t', rest @ ..] = text {
                    text = rest;
                }
            }
            if text == heredoc.delimiter {
                self.paint(line..line_end, Kind::Keyword);
                (body_end, after) = (line, line_end);
                break;
            }
            line = line_end + 1;
        }
        let first = &self.b[start.min(body_end)..self.line_end(start.min(body_end), body_end)];
        if first.starts_with(b"#!") && first.trim_ascii_end().ends_with(b"sh") {
            self.code(start, body_end, None, false);
        } else if heredoc.quoted {
            self.paint(start.min(body_end)..body_end, Kind::String);
        } else {
            self.expansions(start, body_end, false);
        }
        after
    }
}

/// Séparateur de mots.
fn is_meta(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\r' | b'\n' | b';' | b'&' | b'|' | b'<' | b'>' | b'(' | b')')
}

fn is_name(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

fn is_keyword(word: &[u8]) -> bool {
    const KEYWORDS: [&str; 19] = [
        "if", "then", "elif", "else", "fi", "for", "select", "while", "until", "do", "done", "case", "esac", "function",
        "time", "{", "}", "!", "[[",
    ];
    KEYWORDS.iter().any(|k| k.as_bytes() == word)
}

/// Longueur du nom si `word` commence par `nom=`, `nom+=` ou `nom[i]=`.
fn assignment(word: &[u8]) -> Option<usize> {
    let mut len = word.iter().take_while(|c| is_name(**c)).count();
    if len == 0 || word[0].is_ascii_digit() {
        return None;
    }
    if word.get(len) == Some(&b'[') {
        len += word[len..].iter().position(|&c| c == b']')? + 1;
    }
    let rest = &word[len..];
    (rest.starts_with(b"=") || rest.starts_with(b"+=")).then_some(len)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Morceaux colorés, sans le texte ordinaire.
    fn spans(text: &str) -> Vec<(&str, Kind)> {
        highlight(text).into_iter().filter(|(_, k)| *k != Kind::Text).map(|(r, k)| (&text[r], k)).collect()
    }

    fn kind_of(text: &str, part: &str) -> Kind {
        let at = text.find(part).unwrap_or_else(|| panic!("{part} absent"));
        let (range, kind) = highlight(text).into_iter().find(|(r, _)| r.contains(&at)).unwrap();
        assert!(range.end >= at + part.len(), "{part} est coupé : {:?}", &text[range]);
        kind
    }

    #[test]
    fn simple_command() {
        assert_eq!(
            spans("tail -n 50 \"$HOME/a b\" 'x' # fin"),
            [
                ("tail", Kind::Command),
                ("-n", Kind::Option),
                ("50", Kind::Number),
                ("\"", Kind::String),
                ("$HOME", Kind::Variable),
                ("/a b\"", Kind::String),
                ("'x'", Kind::String),
                ("# fin", Kind::Comment),
            ]
        );
    }

    #[test]
    fn hash_inside_a_word_is_not_a_comment() {
        assert_eq!(spans("echo a#b"), [("echo", Kind::Command)]);
        assert_eq!(spans("echo $#"), [("echo", Kind::Command), ("$#", Kind::Variable)]);
    }

    #[test]
    fn keywords_only_in_command_position() {
        let text = "if ! command -v git >/dev/null 2>&1; then echo if; fi";
        assert_eq!(kind_of(text, "if"), Kind::Keyword);
        assert_eq!(kind_of(text, "git"), Kind::Command);
        assert_eq!(kind_of(text, "2>&"), Kind::Operator);
        assert_eq!(kind_of(text, "then"), Kind::Keyword);
        assert_eq!(kind_of(text, " if"), Kind::Text);
        assert_eq!(kind_of(text, "fi"), Kind::Keyword);
    }

    #[test]
    fn assignments_and_arrays() {
        let text = "CLE=\"$HOME/x\" l=(un deux) IFS= read -r X";
        assert_eq!(kind_of(text, "CLE"), Kind::Variable);
        assert_eq!(kind_of(text, "un deux"), Kind::Text);
        assert_eq!(kind_of(text, "read"), Kind::Command);
    }

    #[test]
    fn case_patterns_do_not_close_a_substitution() {
        let text = "x=$(case $1 in a|b) ls;; *) pwd;; esac); date";
        assert_eq!(kind_of(text, "in"), Kind::Keyword);
        assert_eq!(kind_of(text, "ls"), Kind::Command);
        assert_eq!(kind_of(text, "pwd"), Kind::Command);
        assert_eq!(kind_of(text, "esac"), Kind::Keyword);
        assert_eq!(kind_of(text, "date"), Kind::Command);
    }

    #[test]
    fn substitution_inside_a_string() {
        let text = "echo \"a $(basename \"$1\") b\" c";
        assert_eq!(kind_of(text, "basename"), Kind::Command);
        assert_eq!(kind_of(text, "$1"), Kind::Variable);
        assert_eq!(kind_of(text, " b\""), Kind::String);
        assert_eq!(kind_of(text, " c"), Kind::Text);
    }

    #[test]
    fn heredoc_script_is_colored_as_code() {
        let text = "cat > f.sh <<'FIN'\n#!/bin/bash\nset -eu\ncat <<EOF\nurl: $URL\nEOF\nFIN\nbash f.sh";
        assert_eq!(kind_of(text, "#!/bin/bash"), Kind::Comment);
        assert_eq!(kind_of(text, "set"), Kind::Command);
        assert_eq!(kind_of(text, "url: "), Kind::String);
        assert_eq!(kind_of(text, "$URL"), Kind::Variable);
        // Après le heredoc, le code reprend.
        assert_eq!(spans(text).last(), Some(&("bash", Kind::Command)));
    }

    #[test]
    fn quoted_heredoc_is_plain_text() {
        let text = "cat <<'FIN'\nl'un $X\nFIN\nls";
        assert_eq!(kind_of(text, "l'un $X"), Kind::String);
        assert_eq!(kind_of(text, "ls"), Kind::Command);
    }

    #[test]
    fn params_win_and_do_not_open_strings() {
        let text = "echo \"{{msg=l'eau}}\" {{x=it's}} -v";
        assert_eq!(kind_of(text, "{{msg=l'eau}}"), Kind::Param);
        assert_eq!(kind_of(text, "{{x=it's}}"), Kind::Param);
        assert_eq!(kind_of(text, "-v"), Kind::Option);
    }

    #[test]
    fn arithmetic_and_tests() {
        let text = "for ((i=0; i<3; i++)); do [[ -f $f && -n x ]] && n=$((n << 2)); done";
        assert_eq!(kind_of(text, "do"), Kind::Keyword);
        assert_eq!(kind_of(text, "-n"), Kind::Option);
        assert_eq!(kind_of(text, "]]"), Kind::Keyword);
        assert_eq!(kind_of(text, "done"), Kind::Keyword);
    }

    /// Pendant la frappe, tout préfixe du texte doit être analysable, et les
    /// morceaux doivent couvrir exactement le texte.
    #[test]
    fn every_prefix_and_suffix_is_covered() {
        let text = "é=\\é; x=${a:-{b}} `ls \"$(cat <<-'É'\n#!/bin/sh\n\t$((1+(2)))\n\tÉ\n)\"` $'a\\'b' ((x)) (( ) \
                    case a in (b) ;; esac }} ) {{p=é}} {{ 2>&1 <<< x &> y \\\n [[ a =~ (b) ]] a=( $ ${ $( ` \" ' \\";
        for (i, _) in text.char_indices() {
            for part in [&text[..i], &text[i..]] {
                let mut at = 0;
                for (range, _) in highlight(part) {
                    assert_eq!(range.start, at);
                    at = range.end;
                }
                assert_eq!(at, part.len());
            }
        }
        for deep in ["$(", "((", "`", "\"$(", "a=(", "${", "<<A\n#!/bin/sh\n"] {
            highlight(&deep.repeat(2000));
        }
    }
}
