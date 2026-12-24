// The local fast path accepts only explicit Calculator requests containing one
// complete arithmetic expression. The application's display supplies the result.
fn symbol(c: char) -> Option<char> {
    Some(match c {
        '０'..='９' => char::from_u32(c as u32 - '０' as u32 + '0' as u32)?,
        '0'..='9' | '+' | '-' | '*' | '/' | '.' | '(' | ')' => c,
        '×' | '＊' => '*',
        '÷' | '／' => '/',
        '＋' => '+',
        '−' | '－' => '-',
        '．' => '.',
        '（' => '(',
        '）' => ')',
        _ => return None,
    })
}

pub fn expression(raw: &str) -> Result<String, String> {
    let mut normalized = String::new();
    for c in raw.trim().trim_end_matches(['=', '＝']).chars() {
        if c.is_whitespace() {
            continue;
        }
        normalized.push(symbol(c).ok_or("算式包含不支持的字符")?);
    }
    if normalized.is_empty() || normalized.len() > 64 {
        return Err("算式须为 1 至 64 个字符".into());
    }
    struct Parser<'a> {
        bytes: &'a [u8],
        at: usize,
        binary: bool,
    }
    impl Parser<'_> {
        fn peek(&self) -> Option<u8> {
            self.bytes.get(self.at).copied()
        }
        fn number(&mut self) -> bool {
            let mut digits = 0;
            while self.peek().is_some_and(|c| c.is_ascii_digit()) {
                digits += 1;
                self.at += 1;
            }
            if self.peek() == Some(b'.') {
                self.at += 1;
                while self.peek().is_some_and(|c| c.is_ascii_digit()) {
                    digits += 1;
                    self.at += 1;
                }
            }
            digits > 0
        }
        fn factor(&mut self) -> bool {
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.at += 1;
            }
            if self.peek() == Some(b'(') {
                self.at += 1;
                if !self.sum() || self.peek() != Some(b')') {
                    return false;
                }
                self.at += 1;
                true
            } else {
                self.number()
            }
        }
        fn product(&mut self) -> bool {
            if !self.factor() {
                return false;
            }
            while matches!(self.peek(), Some(b'*' | b'/')) {
                self.at += 1;
                self.binary = true;
                if !self.factor() {
                    return false;
                }
            }
            true
        }
        fn sum(&mut self) -> bool {
            if !self.product() {
                return false;
            }
            while matches!(self.peek(), Some(b'+' | b'-')) {
                self.at += 1;
                self.binary = true;
                if !self.product() {
                    return false;
                }
            }
            true
        }
    }
    let mut parser = Parser {
        bytes: normalized.as_bytes(),
        at: 0,
        binary: false,
    };
    if !parser.sum() || parser.at != normalized.len() || !parser.binary {
        return Err("需要完整的四则运算算式".into());
    }
    Ok(normalized)
}

fn valid_suffix(suffix: &str) -> bool {
    let suffix = suffix.trim_matches(['。', '，', ',', '！', '？', '?', '!']);
    let mut clauses = suffix.split(['。', '，', ',', '；', ';']);
    let first = clauses.next().unwrap_or("");
    if ![
        "",
        "并读取主显示区结果",
        "并读取主显示区的新结果",
        "并读取主显示结果",
        "并核对主显示区结果",
        "并读取结果",
        "并告诉我结果",
        "并给出结果",
        "告诉我结果",
        "并读回结果",
        "结果是多少",
        "等于多少",
        "是多少",
        "求结果",
        "并显示结果",
    ]
    .contains(&first)
    {
        return false;
    }
    clauses.all(|s| {
        [
            "",
            "只用辅助功能和键盘",
            "不要调用截图或看屏",
            "不打开其它应用",
            "不打开其他应用",
            "不要截图",
            "不要看屏",
            "不要截图或看屏",
            "告诉我数值",
        ]
        .contains(&s)
    })
}

pub fn requested(goal: &str) -> Option<String> {
    let compact: String = goal.trim().chars().filter(|c| !c.is_whitespace()).collect();
    let at = compact
        .char_indices()
        .find(|(_, c)| symbol(*c).is_some())?
        .0;
    let prefix: String = compact[..at]
        .chars()
        .filter(|c| !matches!(c, '，' | ',' | ':' | '：'))
        .collect();
    let prefix = prefix.trim_start_matches("请").trim_start_matches("帮我");
    if ![
        "计算",
        "打开计算器计算",
        "打开计算器帮我计算",
        "打开计算器然后计算",
        "打开计算器在计算器里计算",
        "打开计算器并计算",
        "打开计算器算",
        "打开计算器算一下",
        "用计算器计算",
        "用计算器算",
        "用计算器算一下",
        "在计算器里计算",
        "在计算器中计算",
        "计算器计算",
        "计算器算",
        "计算器算一下",
        "打开计算器",
    ]
    .contains(&prefix)
    {
        return None;
    }
    let rest = &compact[at..];
    let end = rest
        .char_indices()
        .find(|(_, c)| symbol(*c).is_none() && !matches!(c, '=' | '＝'))
        .map_or(rest.len(), |(index, _)| index);
    if !valid_suffix(&rest[end..]) {
        return None;
    }
    expression(&rest[..end]).ok()
}

// Resolve a narrow follow-up against a value read from Calculator's actual
// main display in the preceding successful task. The caller rechecks that
// display before replacing it, so this reference cannot go stale silently.
pub fn continuation(goal: &str, previous: &str) -> Option<String> {
    let compact: String = goal.trim().chars().filter(|c| !c.is_whitespace()).collect();
    let compact = compact.trim_start_matches("请").trim_start_matches("帮我");
    let rest = [
        "继续用计算器把刚才得到的结果再",
        "继续用计算器把刚才的结果再",
        "继续用计算器把刚才的结果",
        "用计算器把刚才得到的结果再",
        "用计算器把刚才的结果再",
        "用计算器把刚才的结果",
        "把刚才得到的结果再",
        "把刚才得到的结果",
        "把刚才的结果再",
        "把刚才的结果",
        "刚才的结果再",
        "在刚才的结果上再",
    ]
    .iter()
    .find_map(|prefix| compact.strip_prefix(prefix))?;
    let (operator, rest) = [
        ("加上", '+'),
        ("加", '+'),
        ("减去", '-'),
        ("减", '-'),
        ("乘以", '*'),
        ("乘", '*'),
        ("除以", '/'),
        ("除", '/'),
    ]
    .iter()
    .find_map(|(word, op)| rest.strip_prefix(word).map(|tail| (*op, tail)))?;
    let end = rest
        .char_indices()
        .find(|(_, c)| !c.is_ascii_digit() && !matches!(c, '０'..='９' | '.' | '．'))
        .map_or(rest.len(), |(index, _)| index);
    let amount = rest[..end]
        .chars()
        .map(symbol)
        .collect::<Option<String>>()?;
    if amount.is_empty() || !valid_suffix(&rest[end..]) {
        return None;
    }
    let previous = normalized_display(previous);
    if previous.is_empty()
        || !previous
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '-' | '.'))
        || previous.parse::<f64>().ok().is_none_or(|n| !n.is_finite())
    {
        return None;
    }
    let previous = if previous.starts_with('-') {
        format!("({previous})")
    } else {
        previous
    };
    expression(&format!("{previous}{operator}{amount}")).ok()
}

// Calculator adds directional marks, grouping separators, and typographic
// operators to its main display. These do not change the entered expression.
pub fn normalized_display(text: &str) -> String {
    text.chars()
        .filter(|c| {
            !c.is_whitespace()
                && !matches!(
                    c,
                    '\u{200e}' | '\u{200f}' | '\u{061c}' | '\u{202a}'..='\u{202e}' | ','
                )
        })
        .map(|c| symbol(c).unwrap_or(c))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn explicit_calculator_requests_are_narrow() {
        assert_eq!(requested("计算 888*199+4"), Some("888*199+4".into()));
        assert_eq!(
            requested("打开计算器，计算888×199+4"),
            Some("888*199+4".into())
        );
        assert_eq!(
            requested("请用计算器计算（12+3）÷5"),
            Some("(12+3)/5".into())
        );
        assert_eq!(
            requested(
                "打开计算器，在计算器里计算 888*199+4 并读取主显示区结果。只用辅助功能和键盘，不要调用截图或看屏，不打开其它应用。"
            ),
            Some("888*199+4".into())
        );
        assert!(requested("打开计算器计算8+2然后把结果发给别人").is_none());
        assert!(requested("计算器怎么计算8+2").is_none());
        assert!(requested("打开计算器").is_none());
        assert!(requested("用计算器计算8+").is_none());
    }
    #[test]
    fn complete_expression_and_display_normalization() {
        assert_eq!(expression("（1.25+2）×-3").unwrap(), "(1.25+2)*-3");
        for invalid in [
            "1+", "1//2", "(1+2", "1+2)", "1.2.3+4", "a+2", "88", "1+2=3",
        ] {
            assert!(expression(invalid).is_err(), "{invalid}");
        }
        assert_eq!(normalized_display("\u{200e}888\u{200e}×199+4"), "888*199+4");
        assert_eq!(normalized_display("\u{200e}176,716"), "176716");
    }
    #[test]
    fn verified_result_can_drive_a_narrow_followup() {
        assert_eq!(
            continuation(
                "继续用计算器把刚才得到的结果再加1，并读取主显示区的新结果，告诉我数值。不要截图或看屏。",
                "176,716"
            ),
            Some("176716+1".into())
        );
        assert_eq!(
            continuation("把刚才的结果乘以2", "-3"),
            Some("(-3)*2".into())
        );
        assert!(continuation("把刚才的结果加1并发给别人", "12").is_none());
        assert!(continuation("把刚才的结果加1", "未核实").is_none());
        assert!(continuation("把刚才的结果加1", "NaN").is_none());
    }
}
