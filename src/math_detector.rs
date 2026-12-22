//! Vietnamese prose vs Math expression detector and LaTeX normalizer (100% pure Rust).

use once_cell::sync::Lazy;
use regex::Regex;

#[derive(Debug, Clone, PartialEq)]
pub enum Segment {
    Text(String),
    Math { latex: String, display: bool },
}

#[derive(Debug, Clone, PartialEq)]
pub enum LineBlock {
    Line(String),
    DisplayMath(String),
}

const VIETNAMESE_DIACRITICS: &str =
    "àáảãạăằắẳẵặâầấẩẫậèéẻẽẹêềếểễệìíỉĩịòóỏõọôồốổỗộơờớởỡợùúủũụưừứửữựỳýỷỹỵđ\
     ÀÁẢÃẠĂẰẮẲẴẶÂẦẤẨẪẬÈÉẺẼẸÊỀẾỂỄỆÌÍỈĨỊÒÓỎÕỌÔỒỐỔỖỘƠỜỚỞỠỢÙÚỦŨỤƯỪỨỬỮỰỲÝỶỸỴĐ";

pub fn clean_pdf_text(s: &str) -> String {
    s.replace('\u{00A0}', " ")
        .replace('\u{00AD}', "-")
        .replace('\r', "")
}

pub fn has_vietnamese_words(text: &str) -> bool {
    text.split(|c: char| !c.is_alphabetic())
        .any(|w| w.chars().count() >= 2 && w.chars().any(|c| VIETNAMESE_DIACRITICS.contains(c)))
}

fn map_superscript_char(c: char) -> Option<char> {
    match c {
        '⁰' => Some('0'),
        '¹' => Some('1'),
        '²' => Some('2'),
        '³' => Some('3'),
        '⁴' => Some('4'),
        '⁵' => Some('5'),
        '⁶' => Some('6'),
        '⁷' => Some('7'),
        '⁸' => Some('8'),
        '⁹' => Some('9'),
        '⁺' => Some('+'),
        '⁻' => Some('-'),
        '⁼' => Some('='),
        '⁽' => Some('('),
        '⁾' => Some(')'),
        'ⁿ' => Some('n'),
        'ⁱ' => Some('i'),
        _ => None,
    }
}

fn map_subscript_char(c: char) -> Option<char> {
    match c {
        '₀' => Some('0'),
        '₁' => Some('1'),
        '₂' => Some('2'),
        '₃' => Some('3'),
        '₄' => Some('4'),
        '₅' => Some('5'),
        '₆' => Some('6'),
        '₇' => Some('7'),
        '₈' => Some('8'),
        '₉' => Some('9'),
        '₊' => Some('+'),
        '₋' => Some('-'),
        '₌' => Some('='),
        'ₐ' => Some('a'),
        'ₑ' => Some('e'),
        'ₓ' => Some('x'),
        'ᵢ' => Some('i'),
        'ⱼ' => Some('j'),
        'ₙ' => Some('n'),
        _ => None,
    }
}

fn replace_unicode_scripts(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < chars.len() {
        if map_superscript_char(chars[i]).is_some() {
            out.push_str("^{");
            while i < chars.len() {
                if let Some(m) = map_superscript_char(chars[i]) {
                    out.push(m);
                    i += 1;
                } else {
                    break;
                }
            }
            out.push('}');
        } else if map_subscript_char(chars[i]).is_some() {
            out.push_str("_{");
            while i < chars.len() {
                if let Some(m) = map_subscript_char(chars[i]) {
                    out.push(m);
                    i += 1;
                } else {
                    break;
                }
            }
            out.push('}');
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

fn extract_balanced_parens(s: &str) -> Option<(&str, usize)> {
    let mut depth = 0i32;
    for (idx, ch) in s.char_indices() {
        if ch == '(' {
            depth += 1;
        } else if ch == ')' {
            depth -= 1;
            if depth == 0 {
                return Some((&s[1..idx], idx + 1));
            }
        }
    }
    None
}

fn convert_radicals(input: &str) -> String {
    let mut s = input.to_string();
    for (sym, prefix) in [('∛', r"\sqrt[3]"), ('√', r"\sqrt")] {
        while let Some(pos) = s.find(sym) {
            let after_idx = pos + sym.len_utf8();
            let rest = s[after_idx..].trim_start();
            if rest.starts_with('(') {
                if let Some((inner, consumed)) = extract_balanced_parens(rest) {
                    s = format!("{}{{{}}}{}", &s[..pos], format!("{}{}", prefix, inner), &rest[consumed..]);
                    // Fix formatting: prefix{inner}
                    // Wait: rebuild cleanly below
                    break;
                }
            }
            break;
        }
    }
    // Clean loop for both radicals
    let mut out = input.to_string();
    for (sym, prefix) in [('∛', r"\sqrt[3]"), ('√', r"\sqrt")] {
        let mut guard = 0;
        while let Some(pos) = out.find(sym) {
            guard += 1;
            if guard > 24 {
                break;
            }
            let after_idx = pos + sym.len_utf8();
            let rest = out[after_idx..].trim_start();
            if rest.starts_with('(') {
                if let Some((inner, consumed)) = extract_balanced_parens(rest) {
                    out = format!("{}{{{}}}{}", format!("{}{}", &out[..pos], prefix), inner, &rest[consumed..]);
                    continue;
                }
            }
            // Grab single token after √
            let tok_len = rest
                .char_indices()
                .take_while(|(_, c)| c.is_alphanumeric() || *c == '^' || *c == '_')
                .last()
                .map(|(idx, c)| idx + c.len_utf8())
                .unwrap_or(0);
            if tok_len > 0 {
                out = format!("{}{{{}}}{}", format!("{}{}", &out[..pos], prefix), &rest[..tok_len], &rest[tok_len..]);
            } else {
                out = format!("{}{{}}{}", format!("{}{}", &out[..pos], prefix), rest);
            }
        }
    }
    let _ = s;
    out
}

static RE_NUM_TAIL: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(-?(?:\\sqrt(?:\[[^\]]+\])?\{[^}]+\}|[A-Za-z0-9]+(?:\^\{[^}]+\}|\^[0-9A-Za-z]|_\{[^}]+\}|_[0-9A-Za-z])?))$").unwrap()
});

static RE_DEN_HEAD: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"^((?:\\sqrt(?:\[[^\]]+\])?\{[^}]+\}|[A-Za-z0-9]+(?:\^\{[^}]+\}|\^[0-9A-Za-z]|_\{[^}]+\}|_[0-9A-Za-z])?))").unwrap()
});

fn convert_slash_fractions(input: &str) -> String {
    let mut out = input.to_string();
    for _ in 0..12 {
        let Some(slash_pos) = out.find('/') else {
            break;
        };
        let left = out[..slash_pos].trim_end();
        let right = out[slash_pos + 1..].trim_start();
        if left.is_empty() || right.is_empty() {
            break;
        }

        // Parse numerator
        let num_res: Option<(usize, String)> = if left.ends_with(')') {
            let mut depth = 0i32;
            let mut found = None;
            for (idx, ch) in left.char_indices().rev() {
                if ch == ')' {
                    depth += 1;
                } else if ch == '(' {
                    depth -= 1;
                    if depth == 0 {
                        found = Some((idx, left[idx + 1..left.len() - 1].to_string()));
                        break;
                    }
                }
            }
            found
        } else {
            RE_NUM_TAIL.captures(left).and_then(|caps| {
                let m = caps.get(1)?;
                Some((m.start(), m.as_str().to_string()))
            })
        };

        // Parse denominator
        let den_res: Option<(String, usize)> = if right.starts_with('(') {
            extract_balanced_parens(right).map(|(inner, end)| (inner.to_string(), end))
        } else {
            RE_DEN_HEAD.captures(right).and_then(|caps| {
                let m = caps.get(1)?;
                Some((m.as_str().to_string(), m.end()))
            })
        };

        if let (Some((num_start, num_str)), Some((den_str, den_end))) = (num_res, den_res) {
            let prefix = &left[..num_start];
            let suffix = &right[den_end..];
            out = format!("{}\\frac{{{}}}{{{}}}{}", prefix, num_str.trim(), den_str.trim(), suffix);
        } else {
            break;
        }
    }
    out
}

pub fn normalize_math_to_latex(expr: &str) -> String {
    let cleaned = clean_pdf_text(expr);
    let mut s = replace_unicode_scripts(cleaned.trim());

    let replacements = [
        ("−", "-"),
        ("–", "-"),
        ("±", r" \pm "),
        ("∓", r" \mp "),
        ("×", r" \times "),
        ("·", r" \cdot "),
        ("÷", r" \div "),
        ("<=", r" \le "),
        (">=", r" \ge "),
        ("≤", r" \le "),
        ("≥", r" \ge "),
        ("≠", r" \ne "),
        ("≈", r" \approx "),
        ("∞", r" \infty "),
        ("⇒", r" \Rightarrow "),
        ("⇔", r" \Leftrightarrow "),
        ("→", r" \to "),
        ("∈", r" \in "),
        ("∉", r" \notin "),
        ("∀", r" \forall "),
        ("∃", r" \exists "),
        ("∑", r"\sum"),
        ("∫", r"\int"),
        ("π", r"\pi"),
        ("α", r"\alpha"),
        ("β", r"\beta"),
        ("γ", r"\gamma"),
        ("δ", r"\delta"),
        ("Δ", r"\Delta"),
        ("θ", r"\theta"),
        ("λ", r"\lambda"),
        ("ω", r"\omega"),
        ("∠", r"\angle "),
        ("△", r"\triangle "),
        ("⊥", r"\perp "),
        ("∥", r"\parallel "),
        ("°", r"^{\circ}"),
    ];
    for (old, new) in replacements {
        s = s.replace(old, new);
    }

    s = convert_radicals(&s);
    s = convert_slash_fractions(&s);

    static RE_MULTI_SPACE: Lazy<Regex> = Lazy::new(|| Regex::new(r"\s{2,}").unwrap());
    RE_MULTI_SPACE.replace_all(s.trim(), " ").to_string()
}

static RE_MATH_SIG: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"[=≤≥≠±×÷√∛∫∑∞→⇔∈∀∃]|[A-Za-z0-9]\s*\^\s*[\{\-0-9A-Za-z]|\([^)]+\)\s*/\s*\([^)]+\)|\b\d+\s*/\s*\d+\b|[A-Za-z]\s*[\+\-−]\s*[0-9A-Za-z]").unwrap()
});

static RE_HEADING: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)^(Câu|Bài|Phần|Ví dụ|Đề|Trang|Chương)\b").unwrap()
});

static RE_LONG_WORD: Lazy<Regex> = Lazy::new(|| Regex::new(r"[A-Za-z]{4,}").unwrap());

pub fn is_pure_math_line(line: &str) -> bool {
    let s = line.trim();
    if s.is_empty() {
        return false;
    }
    if (s.starts_with("$$") && s.ends_with("$$")) || (s.starts_with(r"\[") && s.ends_with(r"\]")) {
        return true;
    }
    if [r"\frac", r"\sqrt", r"\begin{", r"\sum", r"\int", r"\lim"].iter().any(|c| s.contains(c))
        && !has_vietnamese_words(s)
    {
        return true;
    }
    if has_vietnamese_words(s) || RE_HEADING.is_match(s) {
        return false;
    }

    let has_sig = RE_MATH_SIG.is_match(s);
    if !has_sig {
        return false;
    }

    let allowed = [
        "sqrt", "frac", "dfrac", "begin", "pmatrix", "bmatrix", "cases", "left", "right",
        "quad", "cdot", "times", "infty", "text", "sin", "cos", "tan", "log", "lim", "det",
    ];
    let bad_words = RE_LONG_WORD
        .find_iter(s)
        .filter(|m| !allowed.contains(&m.as_str().to_lowercase().as_str()))
        .count();
    bad_words == 0
}

static RE_EXPLICIT_MATH: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(\$\$[^$]+\$\$|\$[^$]+\$|\\\[.+?\\\]|\\\(.+?\\\))").unwrap()
});

static RE_INLINE_MATH: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r"(\\(?:frac|sqrt|sum|int|lim)\b[^\s,.;]*|[A-Za-z]\s*\([^)]{1,12}\)\s*=\s*[^,.;!?]{2,60}|\([^)]+\)\s*/\s*\([^)]+\)|[A-Za-z0-9]+\s*\^\s*(?:\{[^}]+\}|-?[0-9A-Za-z]+)(?:\s*[\+\-−=≤≥≠]\s*[A-Za-z0-9\^\{\}\(\)\/\+\-−\s]+)?|[√∛]\(?[A-Za-z0-9\^\+\-−\s]+\)?|[A-Za-z]\s*[=≤≥≠∈]\s*-?[A-Za-z0-9\/\^\(\)\+\-−]+)",
    )
    .unwrap()
});

pub fn parse_line_into_segments(line: &str) -> Vec<Segment> {
    let cleaned = clean_pdf_text(line);
    let s = cleaned.trim();
    if s.is_empty() {
        return vec![];
    }

    if (s.starts_with("$$") && s.ends_with("$$") && s.len() > 4)
        || (s.starts_with(r"\[") && s.ends_with(r"\]") && s.len() > 4)
    {
        return vec![Segment::Math {
            latex: normalize_math_to_latex(&s[2..s.len() - 2]),
            display: true,
        }];
    }

    if s.contains('$') || s.contains(r"\(") {
        let mut segs = Vec::new();
        let mut last = 0;
        for m in RE_EXPLICIT_MATH.find_iter(s) {
            if m.start() > last {
                segs.push(Segment::Text(s[last..m.start()].to_string()));
            }
            let raw = m.as_str();
            let (inner, disp) = if (raw.starts_with("$$") && raw.ends_with("$$"))
                || (raw.starts_with(r"\[") && raw.ends_with(r"\]"))
            {
                (&raw[2..raw.len() - 2], true)
            } else if raw.starts_with('$') {
                (&raw[1..raw.len() - 1], false)
            } else {
                (&raw[2..raw.len() - 2], false)
            };
            segs.push(Segment::Math {
                latex: normalize_math_to_latex(inner),
                display: disp,
            });
            last = m.end();
        }
        if last < s.len() {
            segs.push(Segment::Text(s[last..].to_string()));
        }
        if !segs.is_empty() {
            return segs;
        }
    }

    if is_pure_math_line(s) {
        return vec![Segment::Math {
            latex: normalize_math_to_latex(s),
            display: true,
        }];
    }

    if let Some((left, right)) = s.split_once(':') {
        let r = right.trim();
        if !r.is_empty() && is_pure_math_line(r) {
            return vec![
                Segment::Text(format!("{}: ", left)),
                Segment::Math {
                    latex: normalize_math_to_latex(r),
                    display: false,
                },
            ];
        }
    }

    let mut segs = Vec::new();
    let mut cursor = 0usize;
    for m in RE_INLINE_MATH.find_iter(s) {
        let mut cand = m.as_str().trim();
        if cand.is_empty() || has_vietnamese_words(cand) {
            continue;
        }
        let mut trail = String::new();
        while let Some(last_ch) = cand.chars().last() {
            if ".,;!?".contains(last_ch) {
                trail.insert(0, last_ch);
                cand = &cand[..cand.len() - last_ch.len_utf8()];
            } else {
                break;
            }
        }
        if cand.is_empty() {
            continue;
        }
        if m.start() > cursor {
            segs.push(Segment::Text(s[cursor..m.start()].to_string()));
        }
        segs.push(Segment::Math {
            latex: normalize_math_to_latex(cand),
            display: false,
        });
        if !trail.is_empty() {
            segs.push(Segment::Text(trail));
        }
        cursor = m.end();
    }

    if segs.is_empty() {
        return vec![Segment::Text(s.to_string())];
    }
    if cursor < s.len() {
        segs.push(Segment::Text(s[cursor..].to_string()));
    }
    segs
}

static RE_BEGIN_ENV: Lazy<Regex> = Lazy::new(|| Regex::new(r"\\begin\{([A-Za-z*]+)\}").unwrap());
static RE_MATRIX_ROW: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"^(?:([A-Za-z])\s*=\s*)?([\[\(])\s*(.+?)\s*([\]\)])$").unwrap());

pub fn group_multiline_math_structures(lines: &[String]) -> Vec<LineBlock> {
    let mut out = Vec::new();
    let mut i = 0;
    let n = lines.len();

    while i < n {
        let s = clean_pdf_text(&lines[i]);
        let s = s.trim();
        if s.is_empty() {
            i += 1;
            continue;
        }

        // 1. Multi-line \begin{env} ... \end{env}
        if let Some(caps) = RE_BEGIN_ENV.captures(s) {
            let env = &caps[1];
            let end_tag = format!("\\end{{{}}}", env);
            if !s.contains(&end_tag) {
                let mut buf = vec![s.to_string()];
                i += 1;
                while i < n {
                    let cur = clean_pdf_text(&lines[i]);
                    let cur_t = cur.trim();
                    buf.push(cur_t.to_string());
                    i += 1;
                    if cur_t.contains(&end_tag) {
                        break;
                    }
                }
                out.push(LineBlock::DisplayMath(buf.join(" ")));
                continue;
            }
        }

        // 2. System of equations starting with '{'
        if s.starts_with('{') && !s.ends_with('}') && i + 1 < n {
            let mut eqs = vec![s.trim_start_matches(['{', ' ']).trim().to_string()];
            let mut j = i + 1;
            while j < n {
                let nxt = clean_pdf_text(&lines[j]);
                let nt = nxt.trim();
                if (nt.starts_with('{') || nt.starts_with('|')) && !has_vietnamese_words(nt) {
                    eqs.push(nt.trim_start_matches(['{', '|', ' ']).trim().to_string());
                    j += 1;
                } else {
                    break;
                }
            }
            if eqs.len() >= 2 {
                let rows: Vec<String> = eqs
                    .into_iter()
                    .filter(|e| !e.is_empty())
                    .map(|e| normalize_math_to_latex(&e))
                    .collect();
                out.push(LineBlock::DisplayMath(format!(
                    r"\begin{{cases}} {} \end{{cases}}",
                    rows.join(r" \\ ")
                )));
                i = j;
                continue;
            }
        }

        // 3. Bracketed matrix across consecutive lines: A = [ 1 -2 3 ] \n [ 4 5 -6 ]
        if let Some(caps) = RE_MATRIX_ROW.captures(s) {
            let open_b = &caps[2];
            let first_row = &caps[3];
            let close_b = &caps[4];
            let pair_ok = (open_b == "[" && close_b == "]") || (open_b == "(" && close_b == ")");
            let first_cols: Vec<String> = first_row.split_whitespace().map(|x| x.to_string()).collect();

            if pair_ok && first_cols.len() >= 2 && !has_vietnamese_words(first_row) && i + 1 < n {
                let mut rows = vec![first_cols];
                let mut j = i + 1;
                while j < n {
                    let nxt = clean_pdf_text(&lines[j]);
                    let nt = nxt.trim();
                    if nt.starts_with(open_b) && nt.ends_with(close_b) {
                        let inner = nt[1..nt.len() - 1].trim();
                        if !has_vietnamese_words(inner) {
                            let cols: Vec<String> = inner.split_whitespace().map(|x| x.to_string()).collect();
                            if cols.len() == rows[0].len() {
                                rows.push(cols);
                                j += 1;
                                continue;
                            }
                        }
                    }
                    break;
                }
                if rows.len() >= 2 {
                    let env_name = if open_b == "[" { "bmatrix" } else { "pmatrix" };
                    let body = rows
                        .iter()
                        .map(|r| {
                            r.iter()
                                .map(|c| normalize_math_to_latex(c))
                                .collect::<Vec<_>>()
                                .join(" & ")
                        })
                        .collect::<Vec<_>>()
                        .join(r" \\ ");
                    let prefix = caps
                        .get(1)
                        .map(|m| format!("{} = ", m.as_str()))
                        .unwrap_or_default();
                    out.push(LineBlock::DisplayMath(format!(
                        "{}\\begin{{{}}} {} \\end{{{}}}",
                        prefix, env_name, body, env_name
                    )));
                    i = j;
                    continue;
                }
            }
        }

        out.push(LineBlock::Line(s.to_string()));
        i += 1;
    }

    out
}
