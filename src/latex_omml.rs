//! Recursive-descent LaTeX to MS Word OMML (Office Math Markup Language) compiler.
//! Generates genuine editable `<m:oMath>` / `<m:oMathPara>` XML for Microsoft Word.

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Command(String),
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    Caret,
    Underscore,
    Ampersand,
    DoubleBackslash,
    Text(char),
}

fn tokenize(input: &str) -> Vec<Token> {
    let mut tokens = Vec::new();
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0;

    while i < chars.len() {
        let c = chars[i];
        match c {
            '\\' => {
                i += 1;
                if i >= chars.len() {
                    break;
                }
                let next = chars[i];
                if next == '\\' {
                    tokens.push(Token::DoubleBackslash);
                    i += 1;
                } else if next.is_ascii_alphabetic() {
                    let start = i;
                    while i < chars.len() && chars[i].is_ascii_alphabetic() {
                        i += 1;
                    }
                    let cmd: String = chars[start..i].iter().collect();
                    tokens.push(Token::Command(cmd));
                } else {
                    tokens.push(Token::Command(next.to_string()));
                    i += 1;
                }
            }
            '{' => {
                tokens.push(Token::LBrace);
                i += 1;
            }
            '}' => {
                tokens.push(Token::RBrace);
                i += 1;
            }
            '[' => {
                tokens.push(Token::LBracket);
                i += 1;
            }
            ']' => {
                tokens.push(Token::RBracket);
                i += 1;
            }
            '^' => {
                tokens.push(Token::Caret);
                i += 1;
            }
            '_' => {
                tokens.push(Token::Underscore);
                i += 1;
            }
            '&' => {
                tokens.push(Token::Ampersand);
                i += 1;
            }
            '\n' | '\r' | '\t' | ' ' => {
                i += 1;
            }
            _ => {
                tokens.push(Token::Text(c));
                i += 1;
            }
        }
    }

    tokens
}

#[derive(Debug, Clone)]
enum Node {
    Group(Vec<Node>),
    Run { text: String, normal: bool },
    Frac { num: Vec<Node>, den: Vec<Node> },
    Sup { base: Vec<Node>, sup: Vec<Node> },
    Sub { base: Vec<Node>, sub: Vec<Node> },
    SubSup { base: Vec<Node>, sub: Vec<Node>, sup: Vec<Node> },
    Rad { deg: Option<Vec<Node>>, body: Vec<Node> },
    Delim { open: String, close: String, body: Vec<Node> },
    Matrix { rows: Vec<Vec<Vec<Node>>>, align: String },
    Nary {
        op: String,
        sub: Option<Vec<Node>>,
        sup: Option<Vec<Node>>,
        body: Vec<Node>,
    },
    LimLow { base: Vec<Node>, lim: Vec<Node> },
    Accent { chr: String, body: Vec<Node> },
    Bar { pos: String, body: Vec<Node> },
}

fn symbol_map(cmd: &str) -> Option<&'static str> {
    match cmd {
        "alpha" => Some("α"),
        "beta" => Some("β"),
        "gamma" => Some("γ"),
        "delta" => Some("δ"),
        "epsilon" | "varepsilon" => Some("ε"),
        "zeta" => Some("ζ"),
        "eta" => Some("η"),
        "theta" | "vartheta" => Some("θ"),
        "iota" => Some("ι"),
        "kappa" => Some("κ"),
        "lambda" => Some("λ"),
        "mu" => Some("μ"),
        "nu" => Some("ν"),
        "xi" => Some("ξ"),
        "pi" | "varpi" => Some("π"),
        "rho" | "varrho" => Some("ρ"),
        "sigma" | "varsigma" => Some("σ"),
        "tau" => Some("τ"),
        "upsilon" => Some("υ"),
        "phi" | "varphi" => Some("φ"),
        "chi" => Some("χ"),
        "psi" => Some("ψ"),
        "omega" => Some("ω"),
        "Gamma" => Some("Γ"),
        "Delta" => Some("Δ"),
        "Theta" => Some("Θ"),
        "Lambda" => Some("Λ"),
        "Xi" => Some("Ξ"),
        "Pi" => Some("Π"),
        "Sigma" => Some("Σ"),
        "Phi" => Some("Φ"),
        "Psi" => Some("Ψ"),
        "Omega" => Some("Ω"),
        "pm" => Some("±"),
        "mp" => Some("∓"),
        "times" => Some("×"),
        "cdot" => Some("·"),
        "div" => Some("÷"),
        "le" | "leq" | "leqslant" => Some("≤"),
        "ge" | "geq" | "geqslant" => Some("≥"),
        "ne" | "neq" => Some("≠"),
        "approx" => Some("≈"),
        "equiv" => Some("≡"),
        "sim" => Some("∼"),
        "propto" => Some("∝"),
        "infty" => Some("∞"),
        "partial" => Some("∂"),
        "nabla" => Some("∇"),
        "forall" => Some("∀"),
        "exists" => Some("∃"),
        "in" => Some("∈"),
        "notin" => Some("∉"),
        "subset" => Some("⊂"),
        "subseteq" => Some("⊆"),
        "cup" => Some("∪"),
        "cap" => Some("∩"),
        "emptyset" | "varnothing" => Some("∅"),
        "to" | "rightarrow" => Some("→"),
        "leftarrow" => Some("←"),
        "Rightarrow" => Some("⇒"),
        "Leftarrow" => Some("⇐"),
        "Leftrightarrow" | "iff" => Some("⇔"),
        "angle" => Some("∠"),
        "perp" => Some("⊥"),
        "parallel" => Some("∥"),
        "triangle" => Some("△"),
        "circ" | "degree" => Some("°"),
        "dots" | "ldots" => Some("…"),
        "cdots" => Some("⋯"),
        "vdots" => Some("⋮"),
        "ddots" => Some("⋱"),
        "{" => Some("{"),
        "}" => Some("}"),
        "," | ";" | ":" | " " => Some(" "),
        "quad" => Some("  "),
        "qquad" => Some("    "),
        "%" => Some("%"),
        _ => None,
    }
}

fn is_function_name(cmd: &str) -> bool {
    matches!(
        cmd,
        "sin" | "cos" | "tan" | "cot" | "sec" | "csc"
            | "arcsin" | "arccos" | "arctan"
            | "sinh" | "cosh" | "tanh"
            | "log" | "ln" | "exp" | "det" | "gcd" | "min" | "max" | "sup" | "inf" | "arg"
    )
}

fn nary_operator(cmd: &str) -> Option<&'static str> {
    match cmd {
        "sum" => Some("∑"),
        "prod" => Some("∏"),
        "int" => Some("∫"),
        "iint" => Some("∬"),
        "iiint" => Some("∭"),
        "oint" => Some("∮"),
        "bigcup" => Some("⋃"),
        "bigcap" => Some("⋂"),
        _ => None,
    }
}

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
}

impl Parser {
    fn new(tokens: Vec<Token>) -> Self {
        Self { tokens, pos: 0 }
    }

    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos)
    }

    fn next(&mut self) -> Option<Token> {
        if self.pos < self.tokens.len() {
            let tok = self.tokens[self.pos].clone();
            self.pos += 1;
            Some(tok)
        } else {
            None
        }
    }

    fn parse_sequence(&mut self, stop_on_rbrace: bool, stop_on_right: bool, stop_on_cell: bool) -> Vec<Node> {
        let mut nodes = Vec::new();
        while let Some(tok) = self.peek() {
            match tok {
                Token::RBrace if stop_on_rbrace => {
                    self.next();
                    break;
                }
                Token::Command(c) if stop_on_right && c == "right" => break,
                Token::Command(c) if stop_on_cell && c == "end" => break,
                Token::Ampersand | Token::DoubleBackslash if stop_on_cell => break,
                _ => {
                    if let Some(atom) = self.parse_atom_with_scripts() {
                        nodes.push(atom);
                    }
                }
            }
        }
        nodes
    }

    fn parse_atom_with_scripts(&mut self) -> Option<Node> {
        let base = self.parse_primary()?;
        let mut sub: Option<Vec<Node>> = None;
        let mut sup: Option<Vec<Node>> = None;

        loop {
            match self.peek() {
                Some(Token::Underscore) => {
                    self.next();
                    sub = Some(self.parse_arg());
                }
                Some(Token::Caret) => {
                    self.next();
                    sup = Some(self.parse_arg());
                }
                _ => break,
            }
        }

        if let Node::Run { ref text, normal: true } = base {
            if text == "lim" && sub.is_some() && sup.is_none() {
                return Some(Node::LimLow {
                    base: vec![base],
                    lim: sub.unwrap(),
                });
            }
        }

        match (sub, sup) {
            (Some(sb), Some(sp)) => Some(Node::SubSup { base: vec![base], sub: sb, sup: sp }),
            (Some(sb), None) => Some(Node::Sub { base: vec![base], sub: sb }),
            (None, Some(sp)) => Some(Node::Sup { base: vec![base], sup: sp }),
            (None, None) => Some(base),
        }
    }

    fn parse_arg(&mut self) -> Vec<Node> {
        match self.peek() {
            Some(Token::LBrace) => {
                self.next();
                self.parse_sequence(true, false, false)
            }
            _ => match self.parse_primary() {
                Some(n) => vec![n],
                None => vec![],
            },
        }
    }

    fn parse_raw_group_text(&mut self) -> String {
        let mut out = String::new();
        if !matches!(self.peek(), Some(Token::LBrace)) {
            return out;
        }
        self.next();
        let mut depth = 1usize;
        while let Some(tok) = self.next() {
            match tok {
                Token::LBrace => {
                    depth += 1;
                    out.push('{');
                }
                Token::RBrace => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                    out.push('}');
                }
                Token::Text(c) => out.push(c),
                Token::LBracket => out.push('['),
                Token::RBracket => out.push(']'),
                Token::Command(c) => {
                    if let Some(sym) = symbol_map(&c) {
                        out.push_str(sym);
                    } else {
                        out.push_str(&c);
                    }
                }
                Token::Caret => out.push('^'),
                Token::Underscore => out.push('_'),
                Token::Ampersand => out.push('&'),
                Token::DoubleBackslash => out.push(' '),
            }
        }
        out
    }

    fn parse_delim_char(&mut self) -> String {
        match self.next() {
            Some(Token::Text('.')) => String::new(),
            Some(Token::Text(c)) => c.to_string(),
            Some(Token::LBracket) => "[".to_string(),
            Some(Token::RBracket) => "]".to_string(),
            Some(Token::Command(c)) => match c.as_str() {
                "{" | "lbrace" => "{".to_string(),
                "}" | "rbrace" => "}".to_string(),
                "|" | "Vert" => "‖".to_string(),
                "vert" => "|".to_string(),
                "langle" => "⟨".to_string(),
                "rangle" => "⟩".to_string(),
                _ => String::new(),
            },
            _ => String::new(),
        }
    }

    fn parse_primary(&mut self) -> Option<Node> {
        let tok = self.next()?;
        match tok {
            Token::LBrace => Some(Node::Group(self.parse_sequence(true, false, false))),
            Token::RBrace | Token::Caret | Token::Underscore | Token::Ampersand | Token::DoubleBackslash => None,
            Token::LBracket => Some(Node::Run { text: "[".to_string(), normal: false }),
            Token::RBracket => Some(Node::Run { text: "]".to_string(), normal: false }),
            Token::Text('-') => Some(Node::Run { text: "−".to_string(), normal: false }),
            Token::Text(c) => Some(Node::Run { text: c.to_string(), normal: false }),
            Token::Command(cmd) => self.parse_command(&cmd),
        }
    }

    fn parse_command(&mut self, cmd: &str) -> Option<Node> {
        match cmd {
            "frac" | "dfrac" | "tfrac" | "cfrac" => {
                let num = self.parse_arg();
                let den = self.parse_arg();
                Some(Node::Frac { num, den })
            }
            "sqrt" => {
                let deg = if matches!(self.peek(), Some(Token::LBracket)) {
                    self.next();
                    let mut deg_nodes = Vec::new();
                    while let Some(t) = self.peek() {
                        if matches!(t, Token::RBracket) {
                            self.next();
                            break;
                        }
                        if let Some(n) = self.parse_atom_with_scripts() {
                            deg_nodes.push(n);
                        }
                    }
                    Some(deg_nodes)
                } else {
                    None
                };
                let body = self.parse_arg();
                Some(Node::Rad { deg, body })
            }
            "left" => {
                let open = self.parse_delim_char();
                let body = self.parse_sequence(false, true, false);
                let mut close = String::new();
                if matches!(self.peek(), Some(Token::Command(c)) if c == "right") {
                    self.next();
                    close = self.parse_delim_char();
                }
                Some(Node::Delim { open, close, body })
            }
            "begin" => {
                let env_name = self.parse_raw_group_text();
                self.parse_environment(env_name.trim())
            }
            "text" | "textrm" | "mathrm" | "operatorname" | "mbox" => {
                let text = self.parse_raw_group_text();
                Some(Node::Run { text, normal: true })
            }
            "mathbb" | "mathbf" | "mathcal" | "boldsymbol" => Some(Node::Group(self.parse_arg())),
            "vec" => Some(Node::Accent { chr: "\u{20D7}".to_string(), body: self.parse_arg() }),
            "hat" | "widehat" => Some(Node::Accent { chr: "\u{0302}".to_string(), body: self.parse_arg() }),
            "bar" | "overline" => Some(Node::Bar { pos: "top".to_string(), body: self.parse_arg() }),
            "underline" => Some(Node::Bar { pos: "bot".to_string(), body: self.parse_arg() }),
            "lim" => Some(Node::Run { text: "lim".to_string(), normal: true }),
            "limits" | "displaystyle" | "textstyle" | "scriptstyle" | "!" => None,
            _ => {
                if let Some(op) = nary_operator(cmd) {
                    let mut sub = None;
                    let mut sup = None;
                    loop {
                        match self.peek() {
                            Some(Token::Command(c)) if c == "limits" => {
                                self.next();
                            }
                            Some(Token::Underscore) => {
                                self.next();
                                sub = Some(self.parse_arg());
                            }
                            Some(Token::Caret) => {
                                self.next();
                                sup = Some(self.parse_arg());
                            }
                            _ => break,
                        }
                    }
                    let body = self.parse_atom_with_scripts().into_iter().collect();
                    return Some(Node::Nary { op: op.to_string(), sub, sup, body });
                }
                if is_function_name(cmd) {
                    return Some(Node::Run { text: cmd.to_string(), normal: true });
                }
                if let Some(sym) = symbol_map(cmd) {
                    return Some(Node::Run { text: sym.to_string(), normal: false });
                }
                Some(Node::Run { text: cmd.to_string(), normal: true })
            }
        }
    }

    fn parse_environment(&mut self, env_name: &str) -> Option<Node> {
        let mut rows: Vec<Vec<Vec<Node>>> = Vec::new();
        let mut current_row: Vec<Vec<Node>> = Vec::new();

        loop {
            let cell = self.parse_sequence(false, false, true);
            current_row.push(cell);

            match self.peek() {
                Some(Token::Ampersand) => {
                    self.next();
                }
                Some(Token::DoubleBackslash) => {
                    self.next();
                    rows.push(current_row);
                    current_row = Vec::new();
                }
                Some(Token::Command(c)) if c == "end" => {
                    self.next();
                    let _end_name = self.parse_raw_group_text();
                    rows.push(current_row);
                    break;
                }
                None => {
                    rows.push(current_row);
                    break;
                }
                _ => {
                    self.next();
                }
            }
        }

        if rows.len() > 1 && rows.last().map(|r| r.len() == 1 && r[0].is_empty()).unwrap_or(false) {
            rows.pop();
        }

        let align = if matches!(env_name, "cases" | "aligned" | "align" | "align*") {
            "left".to_string()
        } else {
            "center".to_string()
        };

        let matrix_node = Node::Matrix { rows, align };
        match env_name {
            "pmatrix" => Some(Node::Delim { open: "(".into(), close: ")".into(), body: vec![matrix_node] }),
            "bmatrix" => Some(Node::Delim { open: "[".into(), close: "]".into(), body: vec![matrix_node] }),
            "Bmatrix" => Some(Node::Delim { open: "{".into(), close: "}".into(), body: vec![matrix_node] }),
            "vmatrix" => Some(Node::Delim { open: "|".into(), close: "|".into(), body: vec![matrix_node] }),
            "Vmatrix" => Some(Node::Delim { open: "‖".into(), close: "‖".into(), body: vec![matrix_node] }),
            "cases" => Some(Node::Delim { open: "{".into(), close: String::new(), body: vec![matrix_node] }),
            _ => Some(matrix_node),
        }
    }
}

pub fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(c),
        }
    }
    out
}

fn emit_run(text: &str, normal: bool, out: &mut String) {
    out.push_str("<m:r>");
    if normal {
        out.push_str("<m:rPr><m:nor/></m:rPr>");
    }
    out.push_str("<w:rPr><w:rFonts w:ascii=\"Cambria Math\" w:hAnsi=\"Cambria Math\"/></w:rPr>");
    out.push_str("<m:t xml:space=\"preserve\">");
    out.push_str(&xml_escape(text));
    out.push_str("</m:t></m:r>");
}

fn emit_nodes(nodes: &[Node], out: &mut String) {
    let mut i = 0;
    while i < nodes.len() {
        if let Node::Run { text, normal } = &nodes[i] {
            let mut combined = text.clone();
            let norm = *normal;
            i += 1;
            while i < nodes.len() {
                if let Node::Run { text: t2, normal: n2 } = &nodes[i] {
                    if *n2 == norm {
                        combined.push_str(t2);
                        i += 1;
                        continue;
                    }
                }
                break;
            }
            emit_run(&combined, norm, out);
            continue;
        }
        emit_node(&nodes[i], out);
        i += 1;
    }
}

fn emit_node(node: &Node, out: &mut String) {
    match node {
        Node::Group(inner) => emit_nodes(inner, out),
        Node::Run { text, normal } => emit_run(text, *normal, out),
        Node::Frac { num, den } => {
            out.push_str("<m:f><m:fPr><m:type m:val=\"bar\"/></m:fPr><m:num>");
            emit_nodes(num, out);
            out.push_str("</m:num><m:den>");
            emit_nodes(den, out);
            out.push_str("</m:den></m:f>");
        }
        Node::Sup { base, sup } => {
            out.push_str("<m:sSup><m:e>");
            emit_nodes(base, out);
            out.push_str("</m:e><m:sup>");
            emit_nodes(sup, out);
            out.push_str("</m:sup></m:sSup>");
        }
        Node::Sub { base, sub } => {
            out.push_str("<m:sSub><m:e>");
            emit_nodes(base, out);
            out.push_str("</m:e><m:sub>");
            emit_nodes(sub, out);
            out.push_str("</m:sub></m:sSub>");
        }
        Node::SubSup { base, sub, sup } => {
            out.push_str("<m:sSubSup><m:e>");
            emit_nodes(base, out);
            out.push_str("</m:e><m:sub>");
            emit_nodes(sub, out);
            out.push_str("</m:sub><m:sup>");
            emit_nodes(sup, out);
            out.push_str("</m:sup></m:sSubSup>");
        }
        Node::Rad { deg, body } => {
            out.push_str("<m:rad>");
            match deg {
                Some(d) => {
                    out.push_str("<m:deg>");
                    emit_nodes(d, out);
                    out.push_str("</m:deg>");
                }
                None => out.push_str("<m:radPr><m:degHide m:val=\"1\"/></m:radPr><m:deg/>"),
            }
            out.push_str("<m:e>");
            emit_nodes(body, out);
            out.push_str("</m:e></m:rad>");
        }
        Node::Delim { open, close, body } => {
            out.push_str("<m:d><m:dPr>");
            out.push_str(&format!("<m:begChr m:val=\"{}\"/>", xml_escape(open)));
            out.push_str(&format!("<m:endChr m:val=\"{}\"/>", xml_escape(close)));
            out.push_str("</m:dPr><m:e>");
            emit_nodes(body, out);
            out.push_str("</m:e></m:d>");
        }
        Node::Matrix { rows, align } => {
            let max_cols = rows.iter().map(|r| r.len()).max().unwrap_or(1).max(1);
            out.push_str("<m:m><m:mPr><m:mcs><m:mc><m:mcPr>");
            out.push_str(&format!("<m:count m:val=\"{}\"/>", max_cols));
            out.push_str(&format!("<m:mcJc m:val=\"{}\"/>", xml_escape(align)));
            out.push_str("</m:mcPr></m:mc></m:mcs></m:mPr>");
            for row in rows {
                out.push_str("<m:mr>");
                for col_idx in 0..max_cols {
                    out.push_str("<m:e>");
                    if let Some(cell) = row.get(col_idx) {
                        emit_nodes(cell, out);
                    }
                    out.push_str("</m:e>");
                }
                out.push_str("</m:mr>");
            }
            out.push_str("</m:m>");
        }
        Node::Nary { op, sub, sup, body } => {
            out.push_str("<m:nary><m:naryPr>");
            out.push_str(&format!("<m:chr m:val=\"{}\"/>", xml_escape(op)));
            out.push_str("<m:limLoc m:val=\"undOvr\"/>");
            if sub.is_none() {
                out.push_str("<m:subHide m:val=\"1\"/>");
            }
            if sup.is_none() {
                out.push_str("<m:supHide m:val=\"1\"/>");
            }
            out.push_str("</m:naryPr><m:sub>");
            if let Some(s) = sub {
                emit_nodes(s, out);
            }
            out.push_str("</m:sub><m:sup>");
            if let Some(s) = sup {
                emit_nodes(s, out);
            }
            out.push_str("</m:sup><m:e>");
            emit_nodes(body, out);
            out.push_str("</m:e></m:nary>");
        }
        Node::LimLow { base, lim } => {
            out.push_str("<m:limLow><m:e>");
            emit_nodes(base, out);
            out.push_str("</m:e><m:lim>");
            emit_nodes(lim, out);
            out.push_str("</m:lim></m:limLow>");
        }
        Node::Accent { chr, body } => {
            out.push_str(&format!("<m:acc><m:accPr><m:chr m:val=\"{}\"/></m:accPr><m:e>", xml_escape(chr)));
            emit_nodes(body, out);
            out.push_str("</m:e></m:acc>");
        }
        Node::Bar { pos, body } => {
            out.push_str(&format!("<m:bar><m:barPr><m:pos m:val=\"{}\"/></m:barPr><m:e>", xml_escape(pos)));
            emit_nodes(body, out);
            out.push_str("</m:e></m:bar>");
        }
    }
}

/// Convert LaTeX to an OMML fragment (`<m:oMath>` or `<m:oMathPara>`) ready to embed inside `<w:p>`.
pub fn latex_to_omml_fragment(latex: &str, display: bool) -> String {
    let mut cleaned = latex.trim();
    if cleaned.starts_with("$$") && cleaned.ends_with("$$") && cleaned.len() >= 4 {
        cleaned = cleaned[2..cleaned.len() - 2].trim();
    } else if cleaned.starts_with('$') && cleaned.ends_with('$') && cleaned.len() >= 2 {
        cleaned = cleaned[1..cleaned.len() - 1].trim();
    } else if cleaned.starts_with(r"\[") && cleaned.ends_with(r"\]") && cleaned.len() >= 4 {
        cleaned = cleaned[2..cleaned.len() - 2].trim();
    } else if cleaned.starts_with(r"\(") && cleaned.ends_with(r"\)") && cleaned.len() >= 4 {
        cleaned = cleaned[2..cleaned.len() - 2].trim();
    }

    let tokens = tokenize(cleaned);
    let mut parser = Parser::new(tokens);
    let ast = parser.parse_sequence(false, false, false);

    let mut inner = String::new();
    emit_nodes(&ast, &mut inner);

    if display {
        format!("<m:oMathPara><m:oMath>{}</m:oMath></m:oMathPara>", inner)
    } else {
        format!("<m:oMath>{}</m:oMath>", inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_fraction_exponent_and_minus() {
        let xml = latex_to_omml_fragment(r"\frac{-b \pm \sqrt{b^2 - 4ac}}{2a}", true);
        assert!(xml.contains("<m:f>"));
        assert!(xml.contains("<m:num>"));
        assert!(xml.contains("<m:den>"));
        assert!(xml.contains("<m:sSup>"));
        assert!(xml.contains("<m:rad>"));
        assert!(xml.contains("−"));
    }

    #[test]
    fn test_matrix_and_cases() {
        let m = latex_to_omml_fragment(r"\begin{pmatrix} 1 & -2 \\ 3 & 4 \end{pmatrix}", false);
        assert!(m.contains("<m:m>"));
        assert!(m.contains("<m:mr>"));
        assert!(m.contains("m:begChr m:val=\"(\""));

        let c = latex_to_omml_fragment(r"\begin{cases} 2x + y = 5 \\ x - 3y = -1 \end{cases}", true);
        assert!(c.contains("m:begChr m:val=\"{\""));
        assert!(c.contains("<m:mr>"));
    }
}
