//! Theme color conversion and syntax-highlighted `TextRun` construction.

use std::ops::Range;

use gpui::{Font, Hsla, TextRun, UnderlineStyle, px, rgb, rgba};
use openide_core::Theme;
use openide_lang::{HighlightSpan, HighlightToken};

/// Maps a [`HighlightToken`] to a GPUI [`Hsla`] color using `theme`.
#[must_use]
pub fn syntax_color(theme: &Theme, token: HighlightToken) -> Hsla {
    let hex = match token {
        HighlightToken::Keyword => theme.syntax.keyword,
        HighlightToken::Function => theme.syntax.function,
        HighlightToken::Type => theme.syntax.type_name,
        HighlightToken::String => theme.syntax.string,
        HighlightToken::Number => theme.syntax.number,
        HighlightToken::Comment => theme.syntax.comment,
        HighlightToken::Operator => theme.syntax.operator,
        HighlightToken::Punctuation => theme.syntax.punctuation,
        HighlightToken::Property => theme.syntax.property,
        HighlightToken::Constant => theme.syntax.constant,
        HighlightToken::Variable => theme.syntax.variable,
        HighlightToken::Attribute => theme.syntax.attribute,
        HighlightToken::Module => theme.syntax.module,
    };
    rgb(hex).into()
}

/// Builds contiguous GPUI [`TextRun`] segments for a single line given document-wide byte `spans`.
#[must_use]
pub fn build_line_text_runs(
    line_byte_range: Range<usize>,
    spans: &[HighlightSpan],
    theme: &Theme,
    font: &Font,
    underline_marked: bool,
) -> Vec<TextRun> {
    let line_len = line_byte_range.end.saturating_sub(line_byte_range.start);
    if line_len == 0 {
        return vec![TextRun {
            len: 1,
            font: font.clone(),
            color: rgba(0x00000000).into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        }];
    }

    let default_color: Hsla = rgb(theme.text).into();
    let underline = underline_marked.then(|| UnderlineStyle {
        color: Some(rgb(theme.accent).into()),
        thickness: px(1.0),
        wavy: false,
    });

    let start_idx = spans.partition_point(|span| span.range.end <= line_byte_range.start);
    let mut runs = Vec::new();
    let mut cursor = line_byte_range.start;

    for span in &spans[start_idx..] {
        if span.range.start >= line_byte_range.end {
            break;
        }
        let seg_start = span.range.start.max(line_byte_range.start);
        let seg_end = span.range.end.min(line_byte_range.end);
        if seg_start > cursor {
            runs.push(TextRun {
                len: seg_start - cursor,
                font: font.clone(),
                color: default_color,
                background_color: None,
                underline,
                strikethrough: None,
            });
        }
        if seg_end > seg_start {
            runs.push(TextRun {
                len: seg_end - seg_start,
                font: font.clone(),
                color: syntax_color(theme, span.token),
                background_color: None,
                underline,
                strikethrough: None,
            });
            cursor = seg_end;
        }
    }

    if cursor < line_byte_range.end {
        runs.push(TextRun {
            len: line_byte_range.end - cursor,
            font: font.clone(),
            color: default_color,
            background_color: None,
            underline,
            strikethrough: None,
        });
    }

    runs
}

#[cfg(test)]
mod tests {
    use gpui::{FontStyle, FontWeight, font};
    use openide_core::Theme;
    use openide_lang::{HighlightSpan, HighlightToken};

    use super::build_line_text_runs;

    #[test]
    fn builds_exact_byte_length_runs_for_highlighted_line() {
        let theme = Theme::openide_dark();
        let test_font = font("monospace");
        let spans = vec![
            HighlightSpan {
                range: 0..2,
                token: HighlightToken::Keyword,
            },
            HighlightSpan {
                range: 3..7,
                token: HighlightToken::Function,
            },
        ];

        let runs = build_line_text_runs(0..10, &spans, &theme, &test_font, false);
        let total: usize = runs.iter().map(|r| r.len).sum();
        assert_eq!(total, 10);
        assert_eq!(runs.len(), 4);
        assert_eq!(runs[0].len, 2);
        assert_eq!(runs[1].len, 1);
        assert_eq!(runs[2].len, 4);
        assert_eq!(runs[3].len, 3);
        let _ = (FontStyle::Normal, FontWeight::NORMAL);
    }
}
