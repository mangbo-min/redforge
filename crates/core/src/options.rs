//! `@redstone(...)` 模块属性解析。
//!
//! 支持的键：
//! * `style = "compact" | "readable"`：映射器选择标准单元风格；
//! * `output = "columns" | "seven_seg"`：物理后端的输出夹具；
//! * `layout = "auto" | "layered" | "linear"`：物理后端默认布局策略。
//!
//! 属性只提供默认值：CLI / Studio / MCP 的显式参数优先级更高。
//! 未知键或非法值产生 `W3010` / `W3011` 告警并被忽略。
//!
//! Module attribute parser for `@redstone(...)`. Attributes provide defaults;
//! explicit CLI / Studio / MCP options take precedence. Unknown keys or invalid
//! values are reported as warnings (`W3010` / `W3011`) and ignored.

use crate::ast::{Attr, ExprKind};
use crate::diag::DiagBag;
use crate::ir::RedstoneOptions;
use crate::physical::build::{LayoutStrategy, OutputStyle};

/// 解析模块上的全部 `@redstone(...)` 属性并合并为一份选项。
/// Parse and merge all `@redstone(...)` attributes on a module.
pub fn parse_redstone_options(attrs: &[Attr], bag: &mut DiagBag) -> RedstoneOptions {
    let mut out = RedstoneOptions::default();
    for attr in attrs {
        if attr.name != "redstone" {
            continue;
        }
        for (key, value) in &attr.args {
            let text = match &value.kind {
                ExprKind::Str(s) => Some(s.trim().to_ascii_lowercase()),
                _ => None,
            };
            match key.as_str() {
                "style" => match text.as_deref() {
                    Some("compact") => out.style = Some("compact".to_string()),
                    Some("readable") => out.style = Some("readable".to_string()),
                    other => bag.warning(
                        "W3010",
                        value.span,
                        format!(
                            "@redstone(style=...) 只接受 \"compact\" 或 \"readable\"，值 {} 已忽略",
                            describe_value(other, value)
                        ),
                    ),
                },
                "output" => match text.as_deref() {
                    Some("columns") => out.output = Some(OutputStyle::Columns),
                    Some("seven_seg") | Some("sevenseg") => {
                        out.output = Some(OutputStyle::SevenSegment)
                    }
                    other => bag.warning(
                        "W3010",
                        value.span,
                        format!(
                            "@redstone(output=...) 只接受 \"columns\" 或 \"seven_seg\"，值 {} 已忽略",
                            describe_value(other, value)
                        ),
                    ),
                },
                "layout" => match LayoutStrategy::parse_checked(text.as_deref().unwrap_or("")) {
                    Some(strategy) => out.layout = Some(strategy),
                    None => bag.warning(
                        "W3010",
                        value.span,
                        format!(
                            "@redstone(layout=...) 只接受 \"auto\"、\"layered\" 或 \"linear\"，值 {} 已忽略",
                            describe_value(text.as_deref(), value)
                        ),
                    ),
                },
                other => bag.warning(
                    "W3011",
                    value.span,
                    format!("未知的 @redstone 属性键 `{}`，已忽略", other),
                ),
            }
        }
    }
    out
}

fn describe_value(lowercased: Option<&str>, expr: &crate::ast::Expr) -> String {
    match lowercased {
        Some(s) => format!("\"{}\"", s),
        None => match &expr.kind {
            ExprKind::Int { value, .. } => value.to_string(),
            _ => "<非字符串>".to_string(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diag::Level;

    fn parse(src: &str) -> (RedstoneOptions, Vec<crate::diag::Diag>) {
        let mut bag = DiagBag::default();
        let tokens = crate::lexer::lex(src, &mut bag);
        let modules = crate::parser::parse(tokens, &mut bag);
        let opts = parse_redstone_options(&modules[0].attrs, &mut bag);
        (opts, bag.items)
    }

    #[test]
    fn parses_all_supported_keys() {
        let (opts, diags) = parse(
            r#"@redstone(style="readable", output="seven_seg", layout="linear")
               module m(input a, output y) { assign y = a; }"#,
        );
        assert!(diags.is_empty(), "{:?}", diags);
        assert_eq!(opts.style.as_deref(), Some("readable"));
        assert_eq!(opts.output, Some(OutputStyle::SevenSegment));
        assert_eq!(opts.layout, Some(LayoutStrategy::Linear));
    }

    #[test]
    fn unknown_key_and_bad_value_warn() {
        let (opts, diags) = parse(
            r#"@redstone(style="fancy", mystery="x")
               module m(input a, output y) { assign y = a; }"#,
        );
        assert!(opts.style.is_none());
        assert!(diags.iter().all(|d| d.level == Level::Warning));
        assert!(diags.iter().any(|d| d.code == "W3010"));
        assert!(diags.iter().any(|d| d.code == "W3011"));
    }
}
