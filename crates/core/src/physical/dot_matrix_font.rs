//! P3 点阵屏配套 64 字符 8×8 字库。
//!
//! 字符集固定为 ASCII `0x20..=0x5F`（空格、标点、数字 `0-9`、大写字母 `A-Z`
//! 与 `[\]^_`），共 64 个字符，正好用 6 位索引表示；输入中的 ASCII 小写字母会
//! 折叠为大写再查表。每个字形是 8 行 × 8 列位图，`row` 字节的最高位
//! `bit 7` 是最左列（列 0），与点阵屏 `data[col]` 的列序一致。
//!
//! 8×8 点阵屏每页显示 1 个字符；16×16 点阵屏按 2×2 宫格每页显示 4 个字符
//! （左上、右上、左下、右下依次取文本中的字符，超出文本的格子留空）。4×4
//! 屏分辨率不足以容纳 8×8 字形，显式不支持。字库只描述软件侧的帧内容生成与
//! 验收 spec 激励；不改变 4×4 / 8×8 / 16×16 已验收板卡的物理几何或基线产物。
//!
//! English summary: the 64-character 8×8 bitmap font that ships with the P3
//! dot-matrix displays. Indices are 6 bits covering ASCII `0x20..=0x5F`
//! (lowercase input folds to uppercase); each glyph is 8 rows of 8 columns,
//! MSB (`bit 7`) is the leftmost column, matching the display `data[col]`
//! order. 8×8 panels show one glyph per page; 16×16 panels tile glyphs in a
//! 2×2 grid (four glyphs per page, unused cells blank). 4×4 panels are too
//! small and are rejected. This is a software font/renderer and spec helper;
//! it never changes the accepted board geometry or baseline artifacts.

/// 字形的行数（每行一个 `u8`，高位在左）。
/// Number of rows in one glyph (one byte per row, MSB leftmost).
pub const GLYPH_ROWS: usize = 8;
/// 字形的列数（1 位/列）。
/// Number of columns in one glyph (one bit per column).
pub const GLYPH_COLS: usize = 8;
/// 字库字符总数。
/// Number of characters in the font.
pub const GLYPH_COUNT: usize = 64;
/// 字符索引位宽（`0..64` 可寻址）。
/// Character index width in bits (`0..64` addressable).
pub const INDEX_BITS: u32 = 6;
/// 字符集首字符：空格 `0x20`。
/// First character in the set: space (`0x20`).
pub const FIRST_CHAR: u8 = 0x20;
/// 字符集末字符：下划线 `0x5F`。
/// Last character in the set: underscore (`0x5F`).
pub const LAST_CHAR: u8 = 0x5F;
/// 字库稳定名称，供 CLI / MCP / Studio 报告使用。
/// Stable font name used in CLI / MCP / Studio reports.
pub const FONT_NAME: &str = "RF8x8-64";

/// 单个字形位图：8 行，每行 `bit 7` 为最左列（列 0）。
/// One glyph bitmap: 8 rows, each row's `bit 7` is the leftmost column (col 0).
pub type Glyph = [u8; GLYPH_ROWS];

/// 把 7 行 5 位（`bit 4` 在左）的 ASCII 点阵放进 8×8 字格：
/// 行 0–6 对应字形顶部 7 行，列 1–5 居中（左 1 格、右 2 格留白），行 7 留空。
/// Place a 7-row, 5-bit (bit 4 leftmost) pattern into the 8×8 cell: rows 0–6
/// hold the pattern, columns 1–5 are centered (one blank column on the left,
/// two on the right), and row 7 stays blank.
const fn pack(rows: [u8; 7]) -> Glyph {
    let mut out = [0u8; GLYPH_ROWS];
    let mut i = 0;
    while i < 7 {
        out[i] = rows[i] << 2;
        i += 1;
    }
    out
}

/// 64 个字符的字形表，下标即 6 位字符索引（`char = 0x20 + index`）。
/// Table of 64 glyphs indexed by the 6-bit character code (`0x20 + index`).
#[rustfmt::skip]
const GLYPHS: [Glyph; GLYPH_COUNT] = [
    // 0x20 ' '
    pack([0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b00000]),
    // 0x21 '!'
    pack([0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00000, 0b00100]),
    // 0x22 '"'
    pack([0b01010, 0b01010, 0b00000, 0b00000, 0b00000, 0b00000, 0b00000]),
    // 0x23 '#'
    pack([0b01010, 0b01010, 0b11111, 0b01010, 0b11111, 0b01010, 0b01010]),
    // 0x24 '$'
    pack([0b00100, 0b01111, 0b10100, 0b01110, 0b00101, 0b11110, 0b00100]),
    // 0x25 '%'
    pack([0b11001, 0b11001, 0b00010, 0b00100, 0b01000, 0b10011, 0b10011]),
    // 0x26 '&'
    pack([0b01100, 0b10010, 0b10100, 0b01000, 0b10101, 0b10010, 0b01101]),
    // 0x27 '\''
    pack([0b00100, 0b00100, 0b00000, 0b00000, 0b00000, 0b00000, 0b00000]),
    // 0x28 '('
    pack([0b00010, 0b00100, 0b01000, 0b01000, 0b01000, 0b00100, 0b00010]),
    // 0x29 ')'
    pack([0b01000, 0b00100, 0b00010, 0b00010, 0b00010, 0b00100, 0b01000]),
    // 0x2A '*'
    pack([0b00000, 0b10101, 0b01110, 0b11111, 0b01110, 0b10101, 0b00000]),
    // 0x2B '+'
    pack([0b00000, 0b00100, 0b00100, 0b11111, 0b00100, 0b00100, 0b00000]),
    // 0x2C ','
    pack([0b00000, 0b00000, 0b00000, 0b00000, 0b00100, 0b00100, 0b01000]),
    // 0x2D '-'
    pack([0b00000, 0b00000, 0b00000, 0b11111, 0b00000, 0b00000, 0b00000]),
    // 0x2E '.'
    pack([0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b00100]),
    // 0x2F '/'
    pack([0b00001, 0b00001, 0b00010, 0b00100, 0b01000, 0b10000, 0b10000]),
    // 0x30 '0'
    pack([0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110]),
    // 0x31 '1'
    pack([0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110]),
    // 0x32 '2'
    pack([0b01110, 0b10001, 0b00001, 0b00010, 0b00100, 0b01000, 0b11111]),
    // 0x33 '3'
    pack([0b11111, 0b00010, 0b00100, 0b00010, 0b00001, 0b10001, 0b01110]),
    // 0x34 '4'
    pack([0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010]),
    // 0x35 '5'
    pack([0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110]),
    // 0x36 '6'
    pack([0b00110, 0b01000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110]),
    // 0x37 '7'
    pack([0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000]),
    // 0x38 '8'
    pack([0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110]),
    // 0x39 '9'
    pack([0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b01100]),
    // 0x3A ':'
    pack([0b00000, 0b00100, 0b00100, 0b00000, 0b00100, 0b00100, 0b00000]),
    // 0x3B ';'
    pack([0b00000, 0b00100, 0b00100, 0b00000, 0b00100, 0b00100, 0b01000]),
    // 0x3C '<'
    pack([0b00010, 0b00100, 0b01000, 0b10000, 0b01000, 0b00100, 0b00010]),
    // 0x3D '='
    pack([0b00000, 0b00000, 0b11111, 0b00000, 0b11111, 0b00000, 0b00000]),
    // 0x3E '>'
    pack([0b01000, 0b00100, 0b00010, 0b00001, 0b00010, 0b00100, 0b01000]),
    // 0x3F '?'
    pack([0b01110, 0b10001, 0b00001, 0b00010, 0b00100, 0b00000, 0b00100]),
    // 0x40 '@'
    pack([0b01110, 0b10001, 0b10111, 0b10101, 0b10111, 0b10000, 0b01110]),
    // 0x41 'A'
    pack([0b01110, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001]),
    // 0x42 'B'
    pack([0b11110, 0b10001, 0b10001, 0b11110, 0b10001, 0b10001, 0b11110]),
    // 0x43 'C'
    pack([0b01110, 0b10001, 0b10000, 0b10000, 0b10000, 0b10001, 0b01110]),
    // 0x44 'D'
    pack([0b11100, 0b10010, 0b10001, 0b10001, 0b10001, 0b10010, 0b11100]),
    // 0x45 'E'
    pack([0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b11111]),
    // 0x46 'F'
    pack([0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b10000]),
    // 0x47 'G'
    pack([0b01110, 0b10001, 0b10000, 0b10111, 0b10001, 0b10001, 0b01110]),
    // 0x48 'H'
    pack([0b10001, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001]),
    // 0x49 'I'
    pack([0b01110, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110]),
    // 0x4A 'J'
    pack([0b00111, 0b00010, 0b00010, 0b00010, 0b00010, 0b10010, 0b01100]),
    // 0x4B 'K'
    pack([0b10001, 0b10010, 0b10100, 0b11000, 0b10100, 0b10010, 0b10001]),
    // 0x4C 'L'
    pack([0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b11111]),
    // 0x4D 'M'
    pack([0b10001, 0b11011, 0b10101, 0b10101, 0b10001, 0b10001, 0b10001]),
    // 0x4E 'N'
    pack([0b10001, 0b11001, 0b10101, 0b10011, 0b10001, 0b10001, 0b10001]),
    // 0x4F 'O'
    pack([0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110]),
    // 0x50 'P'
    pack([0b11110, 0b10001, 0b10001, 0b11110, 0b10000, 0b10000, 0b10000]),
    // 0x51 'Q'
    pack([0b01110, 0b10001, 0b10001, 0b10001, 0b10101, 0b10010, 0b01101]),
    // 0x52 'R'
    pack([0b11110, 0b10001, 0b10001, 0b11110, 0b10100, 0b10010, 0b10001]),
    // 0x53 'S'
    pack([0b01111, 0b10000, 0b10000, 0b01110, 0b00001, 0b00001, 0b11110]),
    // 0x54 'T'
    pack([0b11111, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100]),
    // 0x55 'U'
    pack([0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110]),
    // 0x56 'V'
    pack([0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01010, 0b00100]),
    // 0x57 'W'
    pack([0b10001, 0b10001, 0b10001, 0b10101, 0b10101, 0b10101, 0b01010]),
    // 0x58 'X'
    pack([0b10001, 0b10001, 0b01010, 0b00100, 0b01010, 0b10001, 0b10001]),
    // 0x59 'Y'
    pack([0b10001, 0b10001, 0b01010, 0b00100, 0b00100, 0b00100, 0b00100]),
    // 0x5A 'Z'
    pack([0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b10000, 0b11111]),
    // 0x5B '['
    pack([0b01110, 0b01000, 0b01000, 0b01000, 0b01000, 0b01000, 0b01110]),
    // 0x5C '\\'
    pack([0b10000, 0b10000, 0b01000, 0b00100, 0b00010, 0b00001, 0b00001]),
    // 0x5D ']'
    pack([0b01110, 0b00010, 0b00010, 0b00010, 0b00010, 0b00010, 0b01110]),
    // 0x5E '^'
    pack([0b00100, 0b01010, 0b10001, 0b00000, 0b00000, 0b00000, 0b00000]),
    // 0x5F '_'
    pack([0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b11111]),
];

/// 字库错误。
/// Font error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FontError {
    /// 字符不在 64 字符集内。
    UnsupportedChar(char),
    /// 点阵屏尺寸无法容纳 8×8 字形（不是至少 8×8 且为 8 的倍数）。
    UnsupportedPanel { rows: usize, cols: usize },
    /// 请求的页码超过总页数。
    PageOutOfRange { page: usize, pages: usize },
}

impl std::fmt::Display for FontError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FontError::UnsupportedChar(ch) => write!(
                f,
                "字库不支持字符 `{ch}`（U+{:04X}）；RF8x8-64 只含 ASCII 0x20–0x5F（空格、标点、数字、大写字母），小写字母会自动折叠为大写",
                *ch as u32
            ),
            FontError::UnsupportedPanel { rows, cols } => write!(
                f,
                "{rows}×{cols} 点阵屏无法容纳 8×8 字库；需要至少 8×8 且边长为 8 的倍数（支持 8×8 / 16×16）"
            ),
            FontError::PageOutOfRange { page, pages } => {
                write!(f, "字库页码 {page} 越界（共 {pages} 页）")
            }
        }
    }
}

impl std::error::Error for FontError {}

/// 字符/字库索引查表：大小写不敏感，返回 6 位索引（0–63）。
/// Look up a character/index with ASCII case folding; returns the 6-bit index (0–63).
pub fn index_of(ch: char) -> Option<u8> {
    let upper = ch.to_ascii_uppercase();
    let code = upper as u32;
    if (FIRST_CHAR as u32..=LAST_CHAR as u32).contains(&code) {
        Some((code - FIRST_CHAR as u32) as u8)
    } else {
        None
    }
}

/// 6 位索引对应的规范字符（大写）；越界返回 `None`。
/// Canonical (uppercase) character for a 6-bit index; `None` when out of range.
pub fn char_of(index: u8) -> Option<char> {
    if (index as usize) < GLYPH_COUNT {
        char::from_u32(FIRST_CHAR as u32 + index as u32)
    } else {
        None
    }
}

/// 6 位索引对应的 8×8 字形；越界返回 `None`。
/// Glyph bitmap for a 6-bit index; `None` when out of range.
pub fn glyph(index: u8) -> Option<&'static Glyph> {
    GLYPHS.get(index as usize)
}

/// 按字符查字形（小写折叠为大写）；不支持的字符返回 `None`。
/// Look up a glyph by character (lowercase folds to uppercase); `None` if unsupported.
pub fn glyph_of(ch: char) -> Option<&'static Glyph> {
    index_of(ch).and_then(glyph)
}

/// 取字形中 `(row, col)` 像素；越界索引或坐标返回 `false`。
/// Pixel at `(row, col)` in a glyph; out-of-range index or coordinate is `false`.
pub fn glyph_pixel(index: u8, row: usize, col: usize) -> bool {
    if row >= GLYPH_ROWS || col >= GLYPH_COLS {
        return false;
    }
    glyph(index).is_some_and(|g| (g[row] >> (GLYPH_COLS - 1 - col)) & 1 != 0)
}

/// 把文本编码成 6 位索引序列；不支持的字符返回 [`FontError::UnsupportedChar`]。
/// Encode text into 6-bit indices; unsupported characters return [`FontError::UnsupportedChar`].
pub fn encode_text(text: &str) -> Result<Vec<u8>, FontError> {
    text.chars()
        .map(|ch| index_of(ch).ok_or(FontError::UnsupportedChar(ch)))
        .collect()
}

/// 一块 `rows × cols` 点阵屏每页能放多少个 8×8 字格；不支持的尺寸返回 `None`。
/// Number of 8×8 cells per page for a `rows × cols` panel; `None` if unsupported.
pub fn glyphs_per_page(rows: usize, cols: usize) -> Option<usize> {
    if rows < GLYPH_ROWS
        || cols < GLYPH_COLS
        || !rows.is_multiple_of(GLYPH_ROWS)
        || !cols.is_multiple_of(GLYPH_COLS)
    {
        return None;
    }
    Some((rows / GLYPH_ROWS) * (cols / GLYPH_COLS))
}

/// 给定文本索引数量所需页数；空文本为 0 页，不支持的屏尺寸返回 `None`。
/// Page count for `text_len` indices; empty text is 0 pages, unsupported panels return `None`.
pub fn page_count(rows: usize, cols: usize, text_len: usize) -> Option<usize> {
    let cells = glyphs_per_page(rows, cols)?;
    if text_len == 0 {
        Some(0)
    } else {
        Some(text_len.div_ceil(cells))
    }
}

/// 把文本页渲染成 `rows × cols` 像素矩阵（`true` 表示灯亮）。
///
/// 字格按 8×8 从左到右、从上到下排列：8×8 每页 1 格，16×16 为 2×2 共 4 格。
/// 本页末尾超出文本的字格留空（空格字形）。`page` 越界返回
/// [`FontError::PageOutOfRange`]；屏尺寸不支持返回 [`FontError::UnsupportedPanel`]。
///
/// Render one text page into a `rows × cols` pixel matrix (`true` = lamp lit).
/// Cells tile left-to-right, top-to-bottom (1 cell on 8×8, 4 cells in a 2×2
/// grid on 16×16); cells past the end of the text stay blank. An out-of-range
/// page returns [`FontError::PageOutOfRange`]; unsupported panels return
/// [`FontError::UnsupportedPanel`].
pub fn render_page(
    rows: usize,
    cols: usize,
    indices: &[u8],
    page: usize,
) -> Result<Vec<Vec<bool>>, FontError> {
    let cells = glyphs_per_page(rows, cols).ok_or(FontError::UnsupportedPanel { rows, cols })?;
    let pages =
        page_count(rows, cols, indices.len()).ok_or(FontError::UnsupportedPanel { rows, cols })?;
    if page >= pages {
        return Err(FontError::PageOutOfRange { page, pages });
    }
    let mut pixels = vec![vec![false; cols]; rows];
    let cell_cols = cols / GLYPH_COLS;
    let base = page * cells;
    for cell in 0..cells {
        let index = indices.get(base + cell).copied().unwrap_or(0);
        let bitmap = glyph(index).unwrap_or(&GLYPHS[0]);
        let cell_row = cell / cell_cols;
        let cell_col = cell % cell_cols;
        for (r, row_bits) in bitmap.iter().enumerate() {
            for c in 0..GLYPH_COLS {
                let lit = (row_bits >> (GLYPH_COLS - 1 - c)) & 1 != 0;
                pixels[cell_row * GLYPH_ROWS + r][cell_col * GLYPH_COLS + c] = lit;
            }
        }
    }
    Ok(pixels)
}

/// 把文本页渲染成 `#` / `.` 的 ASCII 预览（每行以换行分隔，不含末尾换行）。
/// Render one text page as `#` / `.` ASCII art (`\n` between rows, no trailing newline).
pub fn ascii_art(
    rows: usize,
    cols: usize,
    indices: &[u8],
    page: usize,
) -> Result<String, FontError> {
    let pixels = render_page(rows, cols, indices, page)?;
    Ok(pixels
        .iter()
        .map(|row| {
            row.iter()
                .map(|&lit| if lit { '#' } else { '.' })
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn character_set_is_the_contiguous_64_code_block() {
        assert_eq!(GLYPH_COUNT, 64);
        assert_eq!(INDEX_BITS, 6);
        assert_eq!(LAST_CHAR - FIRST_CHAR + 1, GLYPH_COUNT as u8);
        for (offset, ch) in (FIRST_CHAR..=LAST_CHAR).map(char::from).enumerate() {
            let index = index_of(ch).expect("every canonical char maps");
            assert_eq!(index as usize, offset);
            assert_eq!(char_of(index), Some(ch));
            assert!(glyph(index).is_some());
        }
        // 大小写折叠：小写字母映射到对应大写字形。
        assert_eq!(index_of('a'), Some(b'A' - 0x20));
        assert_eq!(index_of('z'), Some(b'Z' - 0x20));
        assert!(index_of('{').is_none());
        assert!(index_of('中').is_none());
        assert!(index_of('\n').is_none());
        assert!(char_of(64).is_none());
        assert!(glyph(64).is_none());
    }

    #[test]
    fn all_64_glyphs_are_distinct_and_fit_the_eight_by_eight_cell() {
        let mut unique = BTreeSet::new();
        for index in 0..GLYPH_COUNT as u8 {
            let bitmap = glyph(index).unwrap();
            assert_eq!(bitmap.len(), 8);
            assert!(
                bitmap.iter().all(|row| row & 0b0000_0011 == 0),
                "glyph {index} uses reserved right margin columns"
            );
            assert_eq!(bitmap[7], 0, "glyph {index} must keep the bottom row blank");
            unique.insert(*bitmap);
        }
        assert_eq!(unique.len(), GLYPH_COUNT);
        assert!(
            glyph(0).unwrap().iter().all(|&row| row == 0),
            "space is blank"
        );
        for index in 1..GLYPH_COUNT as u8 {
            assert!(
                glyph(index).unwrap().iter().any(|&row| row != 0),
                "glyph {index} must be visible"
            );
        }
    }

    #[test]
    fn glyph_bit_orientation_puts_bit7_at_the_leftmost_column() {
        // 'A' 第 0 行是 `.###.`，放在列 1–5 即列 2/3/4 亮：bit5|bit4|bit3 = 0b0011_1000。
        let a = glyph_of('a').unwrap();
        assert_eq!(a, glyph_of('A').unwrap());
        assert_eq!(a[0], 0b0011_1000);
        for col in 0..8 {
            assert_eq!(
                glyph_pixel(index_of('A').unwrap(), 0, col),
                matches!(col, 2..=4)
            );
        }
        // '1' 底行 `.111.` -> 列 2/3/4 亮。
        assert_eq!(glyph_of('1').unwrap()[6], 0b0011_1000);
        // `_` 底行是 5 个连续像素，位于列 1–5。
        assert_eq!(glyph_of('_').unwrap()[6], 0b0111_1100);
    }

    #[test]
    fn encode_text_folds_case_and_reports_unsupported_characters() {
        assert_eq!(encode_text("RF-8").unwrap(), vec![50, 38, 13, 24]);
        assert_eq!(encode_text("rf-8").unwrap(), encode_text("RF-8").unwrap());
        assert_eq!(encode_text("").unwrap(), Vec::<u8>::new());
        assert_eq!(encode_text("R中"), Err(FontError::UnsupportedChar('中')));
        assert!(encode_text("{").is_err());
    }

    #[test]
    fn page_layout_matches_panel_sizes() {
        assert_eq!(glyphs_per_page(4, 4), None);
        assert_eq!(glyphs_per_page(8, 8), Some(1));
        assert_eq!(glyphs_per_page(16, 16), Some(4));
        assert_eq!(glyphs_per_page(12, 8), None);
        assert_eq!(page_count(8, 8, 0), Some(0));
        assert_eq!(page_count(8, 8, 1), Some(1));
        assert_eq!(page_count(8, 8, 3), Some(3));
        assert_eq!(page_count(16, 16, 4), Some(1));
        assert_eq!(page_count(16, 16, 5), Some(2));

        let indices = encode_text("RF").unwrap();
        let p0 = render_page(8, 8, &indices, 0).unwrap();
        assert_eq!(p0.len(), 8);
        assert_eq!(p0[0].len(), 8);
        let r_glyph = glyph_of('R').unwrap();
        for row in 0..8 {
            for (col, &lit) in p0[row].iter().enumerate() {
                assert_eq!(lit, (r_glyph[row] >> (7 - col)) & 1 != 0);
            }
        }
        assert!(render_page(8, 8, &indices, 2).is_err());

        let quad = encode_text("RF").unwrap();
        let page = render_page(16, 16, &quad, 0).unwrap();
        // 左上角 'R'，右上角 'F'，下半页空白（超出文本的格子留空）。
        let f_glyph = glyph_of('F').unwrap();
        for row in 0..8 {
            for col in 0..8 {
                assert_eq!(page[row][col], (r_glyph[row] >> (7 - col)) & 1 != 0);
                assert_eq!(page[row][8 + col], (f_glyph[row] >> (7 - col)) & 1 != 0);
                assert!(!page[8 + row][col]);
                assert!(!page[8 + row][8 + col]);
            }
        }
        let art = ascii_art(16, 16, &quad, 0).unwrap();
        assert_eq!(art.lines().count(), 16);
        assert!(art.lines().all(|line| line.len() == 16));
    }

    #[test]
    fn second_page_wraps_to_the_next_four_glyphs_on_16x16() {
        let indices = encode_text("RF8!").unwrap();
        assert_eq!(page_count(16, 16, indices.len()), Some(1));
        let indices = encode_text("RF8!A").unwrap();
        assert_eq!(page_count(16, 16, indices.len()), Some(2));
        let page1 = render_page(18, 16, &encode_text("RF8!A").unwrap(), 0);
        assert!(matches!(page1, Err(FontError::UnsupportedPanel { .. })));
        // 用合法的 16×16 屏验证第 2 页只有左上角 'A'，其余格为空。
        let page1 = render_page(16, 16, &indices, 1).unwrap();
        let a_glyph = glyph_of('A').unwrap();
        for row in 0..8 {
            for col in 0..8 {
                assert_eq!(page1[row][col], (a_glyph[row] >> (7 - col)) & 1 != 0);
                assert!(!page1[row][8 + col]);
                assert!(!page1[8 + row][col]);
                assert!(!page1[8 + row][8 + col]);
            }
        }
    }
}
