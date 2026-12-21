//! Minimal, defensive PGN reader for the games served by Lichess and
//! chess.com: headers plus the main-line moves in SAN.
//!
//! Comments (including chess.com's `[%eval ...]` annotations), variations,
//! NAGs, move numbers, and results are stripped. Malformed input yields
//! whatever was parsed rather than failing.

use std::collections::HashMap;

/// A parsed PGN: headers plus the main-line moves.
#[derive(Debug, Clone, Default, PartialEq, uniffi::Record)]
pub struct PgnDocument {
    /// PGN tag pairs, e.g. `White` -> `alice`.
    pub headers: HashMap<String, String>,
    /// Main-line SAN tokens (no move numbers, comments, variations, or NAGs).
    /// Check/mate suffixes are preserved.
    pub moves: Vec<String>,
}

/// Parse a PGN document.
pub fn parse_pgn(text: &str) -> PgnDocument {
    let mut headers = HashMap::new();
    let mut move_text = String::new();
    let mut in_moves = false;

    // Headers: lines like [White "alice"]. Move text starts after them.
    for raw_line in text.lines() {
        let line = raw_line.trim();
        if !in_moves {
            if line.starts_with('[') && line.ends_with(']') {
                if let Some((key, value)) = parse_header_line(line) {
                    headers.insert(key, value);
                }
                continue;
            }
            if line.is_empty() {
                continue;
            }
            in_moves = true;
        }
        if in_moves {
            move_text.push_str(line);
            move_text.push(' ');
        }
    }

    PgnDocument {
        headers,
        moves: extract_moves(&move_text),
    }
}

fn parse_header_line(line: &str) -> Option<(String, String)> {
    // [Key "Value"]
    let mut content = line.strip_prefix('[')?;
    if let Some(stripped) = content.strip_suffix(']') {
        content = stripped;
    }
    let space = content.find(' ')?;
    let key = &content[..space];
    let mut value = content[space + 1..].trim().to_string();
    if value.len() >= 2 && value.starts_with('"') && value.ends_with('"') {
        value = value[1..value.len() - 1].to_string();
    }
    if key.is_empty() {
        return None;
    }
    Some((key.to_string(), value))
}

/// Strip comments, variations, NAGs, move numbers, and results; keep SAN
/// tokens in order. Handles parenthesised promotions (e8(Q) -> e8=Q).
fn extract_moves(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut out: Vec<String> = Vec::new();
    let mut i = 0usize;
    let end = chars.len();

    while i < end {
        let c = chars[i];

        // Comments { ... } (possibly nested; the text is joined so only brace
        // matching matters).
        if c == '{' {
            let mut depth = 1;
            i += 1;
            while i < end && depth > 0 {
                if chars[i] == '{' {
                    depth += 1;
                }
                if chars[i] == '}' {
                    depth -= 1;
                }
                i += 1;
            }
            continue;
        }

        // Variations ( ... ) — skip the entire variation.
        if c == '(' {
            let mut depth = 1;
            i += 1;
            while i < end && depth > 0 {
                if chars[i] == '(' {
                    depth += 1;
                }
                if chars[i] == ')' {
                    depth -= 1;
                }
                i += 1;
            }
            continue;
        }

        // NAGs $n and semicolon comments ; ...
        if c == '$' {
            i += 1;
            while i < end && chars[i].is_numeric() {
                i += 1;
            }
            continue;
        }
        if c == ';' {
            while i < end && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }

        if c == '*' {
            i += 1;
            continue;
        }

        if c.is_whitespace() {
            i += 1;
            continue;
        }

        // Move number: "12." or "12...". Pawn moves never start with a digit,
        // so a leading digit run followed by '.' is a move number.
        if c.is_numeric() {
            let mut j = i;
            while j < end && chars[j].is_numeric() {
                j += 1;
            }
            if j < end && chars[j] == '.' {
                i = j + 1;
                while i < end && chars[i] == '.' {
                    i += 1;
                }
                continue;
            }
            // Otherwise fall through to token reading (defensive).
        }

        // SAN token: read until whitespace or a structural character.
        let start = i;
        while i < end {
            let ch = chars[i];
            if ch.is_whitespace() || ch == '{' || ch == '(' || ch == ')' || ch == ';' || ch == '$'
            {
                break;
            }
            i += 1;
        }
        let mut token: String = chars[start..i].iter().collect();
        if token.is_empty() {
            i += 1;
            continue;
        }

        // Game results are not moves.
        if token == "1-0" || token == "0-1" || token == "1/2-1/2" {
            continue;
        }

        // Strip trailing punctuation annotations (?, !, and combinations);
        // + and # are kept because they are part of SAN.
        while token.ends_with('?') || token.ends_with('!') {
            token.pop();
            if token.is_empty() {
                break;
            }
        }
        if token.is_empty() {
            continue;
        }

        // Parenthesised promotion: e8(Q)
        if i < end && chars[i] == '(' {
            let promotion_looks_valid = token
                .chars()
                .last()
                .map(|c| c.is_alphanumeric())
                .unwrap_or(false);
            if promotion_looks_valid {
                let mut j = i + 1;
                let mut piece = String::new();
                while j < end && chars[j] != ')' {
                    piece.push(chars[j]);
                    j += 1;
                }
                if j < end {
                    i = j + 1;
                    token.push('=');
                    token.push_str(&piece);
                }
            }
        }

        out.push(token);
    }

    out
}

/// SAN normalisation for matching engine output against PGN tokens:
/// strips check/mate/annotation suffixes and converts `e8(Q)` to `e8=Q`.
pub fn normalize_san(san: &str) -> String {
    let mut s = san.trim().to_string();
    while let Some(last) = s.chars().last() {
        if "+#?!".contains(last) {
            s.pop();
        } else {
            break;
        }
    }
    // e8(Q) -> e8=Q
    if let Some(open) = s.find('(') {
        if s.ends_with(')') {
            let base = &s[..open];
            let piece = &s[open + 1..s.len() - 1];
            s = format!("{base}={piece}");
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_headers_and_moves() {
        let pgn = "[Event \"?\"]\n[White \"alice\"]\n[Black \"bob\"]\n[Result \"1-0\"]\n\n1. e4 e5 2. Nf3 Nc6 3. Bb5 a6 1-0\n";
        let doc = parse_pgn(pgn);
        assert_eq!(doc.headers.get("White").map(String::as_str), Some("alice"));
        assert_eq!(doc.headers.get("Result").map(String::as_str), Some("1-0"));
        assert_eq!(doc.moves, ["e4", "e5", "Nf3", "Nc6", "Bb5", "a6"]);
    }

    #[test]
    fn strips_comments_variations_and_nags() {
        let pgn = "1. d4 {[%eval 0.21]} d5 (1... Nf6 2. c4) 2. c4 $1 e6 3. Nc3 Bb4{Good} 1/2-1/2";
        let doc = parse_pgn(pgn);
        assert_eq!(doc.moves, ["d4", "d5", "c4", "e6", "Nc3", "Bb4"]);
    }

    #[test]
    fn chess_com_style_pgn_with_eval_comments() {
        // chess.com archive PGNs carry [%clk ...] and [%eval ...] comments and
        // no header block at all.
        let pgn = "1. e4 {[%clk 0:02:59.5] [%eval 0.2]} e5 {[%clk 0:02:58.0] [%eval 0.3]} 2. Nf3 {[%eval 0.2]} Nc6 1-0";
        let doc = parse_pgn(pgn);
        assert_eq!(doc.moves, ["e4", "e5", "Nf3", "Nc6"]);
    }

    #[test]
    fn check_mate_and_special_moves() {
        let pgn = "1. e4 e5 2. Qh5 Nc6 3. Bc4 Nf6?? 4. Qxf7# 1-0";
        let doc = parse_pgn(pgn);
        assert_eq!(doc.moves, ["e4", "e5", "Qh5", "Nc6", "Bc4", "Nf6", "Qxf7#"]);
    }

    #[test]
    fn promotion_notations() {
        let doc1 = parse_pgn("1. e4 d5 2. exd5 c6 3. dxc6 Bf5 4. cxb7 Na6 5. bxa8=Q");
        assert_eq!(doc1.moves.last().map(String::as_str), Some("bxa8=Q"));
        let doc2 = parse_pgn("1. e4 d5 2. exd5 c6 3. dxc6 Bf5 4. cxb7 Na6 5. bxa8(Q)");
        assert_eq!(doc2.moves.last().map(String::as_str), Some("bxa8=Q"));
    }

    #[test]
    fn san_normalization() {
        assert_eq!(normalize_san("Qxf7#"), "Qxf7");
        assert_eq!(normalize_san("e8=Q+"), "e8=Q");
        assert_eq!(normalize_san("e8(Q)"), "e8=Q");
        assert_eq!(normalize_san("Nf3"), "Nf3");
    }
}