//! In-place translation: the recognized lines are regrouped into paragraphs, translated with
//! the free Microsoft Translator service that the Edge browser uses (the same engine as Bing
//! Translator, reached without a key), and handed back as blocks that can be drawn over the text they replace.
//!
//! Everything here is plain data processing; the network is reached through a `Transport`
//! function, so it is unit tested without one.

use crate::{
    livetext::{is_cjk, TextLine},
    settings::TranslateTarget,
};
use std::collections::HashMap;

/// `(method, url, headers, body)` -> `(HTTP status, response body)`.
pub type Transport<'a> =
    dyn Fn(&str, &str, &[(&str, &str)], Option<&[u8]>) -> Result<(u32, Vec<u8>), String> + 'a;

/// Edge's translation endpoint. It takes a JSON array of plain strings and needs no token (the
/// older `edge.microsoft.com/translate/auth` + `api-edge.cognitive.microsofttranslator.com` pair
/// was retired and now answers 404). The reply has the Translator v3 shape.
const TRANSLATE_URL: &str =
    "https://edge.microsoft.com/translate/translatetext?from=&isEnterpriseClient=false&to=";
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0.0.0 Safari/537.36 Edg/126.0.0.0";
/// Requests are split to stay well under the service limits (1000 items, 50000 characters).
const BATCH_ITEMS: usize = 40;
const BATCH_CHARS: usize = 4500;

// ---------------------------------------------------------------- paragraphs

/// A block of text that reads as one paragraph, in the coordinates of the lines it came from.
#[derive(Clone, Debug, PartialEq)]
pub struct Paragraph {
    /// Left, top, right, bottom.
    pub rect: [f32; 4],
    /// How many visual rows the paragraph spans.
    pub rows: usize,
    pub text: String,
    /// The rect of the last row added, used to decide whether the next row continues it.
    last: [f32; 4],
}

impl Paragraph {
    /// Distance between the baselines of consecutive rows (the row height for one row).
    pub fn pitch(&self) -> f32 {
        (self.rect[3] - self.rect[1]) / self.rows.max(1) as f32
    }
}

struct Row {
    id: usize,
    rect: [f32; 4],
    text: String,
}

fn union(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    [
        a[0].min(b[0]),
        a[1].min(b[1]),
        a[2].max(b[2]),
        a[3].max(b[3]),
    ]
}

/// Append `next` to `into`, with a space unless either side is Chinese/Japanese text.
fn join(into: &mut String, next: &str) {
    let (Some(last), Some(first)) = (into.chars().last(), next.chars().next()) else {
        into.push_str(next);
        return;
    };
    if !(is_cjk(last) || is_cjk(first) || last.is_whitespace()) {
        into.push(' ');
    }
    into.push_str(next);
}

fn continues(paragraph: &Paragraph, row: &Row) -> bool {
    let previous = paragraph.last;
    let (previous_height, height) = (previous[3] - previous[1], row.rect[3] - row.rect[1]);
    let small = previous_height.min(height).max(1.);
    let similar = previous_height.max(height) <= small * 1.35;
    let gap = row.rect[1] - previous[3];
    let near = gap >= -0.3 * small && gap <= 0.45 * small;
    let aligned =
        row.rect[0] >= previous[0] - 1.5 * small && row.rect[0] <= previous[0] + 2.5 * small;
    // A line that wraps runs (nearly) to the right edge of the paragraph.
    let full = previous[2] + 1.5 * previous_height >= paragraph.rect[2].max(row.rect[2]);
    similar && near && aligned && full
}

/// Regroup recognized lines (in reading order) into paragraphs: pieces of one visual row are
/// joined, and rows that wrap into each other become one paragraph, so a sentence is translated
/// as a whole instead of line by line.
pub fn group(lines: &[TextLine]) -> Vec<Paragraph> {
    let mut rows: Vec<Row> = Vec::new();
    for line in lines {
        let text: String = line.chars.iter().collect();
        let text = text.trim();
        if text.is_empty() {
            continue;
        }
        let height = line.rect[3] - line.rect[1];
        match rows.last_mut() {
            Some(row) if row.id == line.row && line.rect[0] - row.rect[2] < 2. * height => {
                row.rect = union(row.rect, line.rect);
                join(&mut row.text, text);
            }
            _ => rows.push(Row {
                id: line.row,
                rect: line.rect,
                text: text.to_string(),
            }),
        }
    }
    let mut paragraphs: Vec<Paragraph> = Vec::new();
    for row in rows {
        // Look back a few paragraphs so that columns read side by side still wrap correctly.
        let found = paragraphs
            .iter_mut()
            .rev()
            .take(6)
            .find(|paragraph| continues(paragraph, &row));
        match found {
            Some(paragraph) => {
                paragraph.rect = union(paragraph.rect, row.rect);
                paragraph.rows += 1;
                paragraph.last = row.rect;
                join(&mut paragraph.text, &row.text);
            }
            None => paragraphs.push(Paragraph {
                rect: row.rect,
                rows: 1,
                text: row.text,
                last: row.rect,
            }),
        }
    }
    paragraphs
}

// ----------------------------------------------------------------- languages

#[derive(Default)]
struct Counts {
    han: usize,
    kana: usize,
    hangul: usize,
    other: usize,
}

fn count(text: &str) -> Counts {
    let mut counts = Counts::default();
    for c in text.chars() {
        match c as u32 {
            0x3040..=0x30FF => counts.kana += 1,
            0xAC00..=0xD7AF | 0x1100..=0x11FF | 0x3130..=0x318F => counts.hangul += 1,
            0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF => counts.han += 1,
            _ if c.is_alphabetic() => counts.other += 1,
            _ => {}
        }
    }
    counts
}

/// The language code to translate `text` into, or `None` when it needs no translation (it has no
/// letters, or is already in the chosen language).
pub fn target_for(target: TranslateTarget, text: &str) -> Option<&'static str> {
    let n = count(text);
    if n.han + n.kana + n.hangul + n.other == 0 {
        return None;
    }
    match target {
        TranslateTarget::Auto => {
            if n.kana + n.hangul > 0 || n.other > n.han {
                Some("zh-Hans")
            } else {
                Some("en")
            }
        }
        TranslateTarget::Chinese => {
            (n.kana > 0 || n.hangul > 0 || n.han < n.other || n.han == 0).then_some("zh-Hans")
        }
        // Text already in English comes back unchanged and is dropped afterwards.
        TranslateTarget::English => Some("en"),
        TranslateTarget::Japanese => (n.kana == 0).then_some("ja"),
        TranslateTarget::Korean => (n.hangul == 0).then_some("ko"),
    }
}

/// The locale to set the text in, so that Han characters get the right regional glyphs.
pub fn locale(text: &str) -> &'static str {
    let n = count(text);
    if n.kana > 0 {
        "ja-jp"
    } else if n.hangul > 0 {
        "ko-kr"
    } else if n.han > 0 {
        "zh-cn"
    } else {
        "en-us"
    }
}

// ---------------------------------------------------------------------- JSON

/// Just enough JSON to build the request and read the response.
mod json {
    use std::fmt::Write as _;

    #[derive(Debug, Clone, PartialEq)]
    pub enum Value {
        Null,
        Bool(bool),
        Number(f64),
        String(String),
        Array(Vec<Value>),
        Object(Vec<(String, Value)>),
    }

    impl Value {
        pub fn get(&self, key: &str) -> Option<&Value> {
            match self {
                Value::Object(items) => items.iter().find(|(k, _)| k == key).map(|(_, v)| v),
                _ => None,
            }
        }
        pub fn index(&self, index: usize) -> Option<&Value> {
            match self {
                Value::Array(items) => items.get(index),
                _ => None,
            }
        }
        pub fn as_str(&self) -> Option<&str> {
            match self {
                Value::String(text) => Some(text),
                _ => None,
            }
        }
    }

    pub fn quote(text: &str) -> String {
        let mut out = String::with_capacity(text.len() + 2);
        out.push('"');
        for c in text.chars() {
            match c {
                '"' => out.push_str("\\\""),
                '\\' => out.push_str("\\\\"),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                c if (c as u32) < 0x20 => {
                    let _ = write!(out, "\\u{:04x}", c as u32);
                }
                c => out.push(c),
            }
        }
        out.push('"');
        out
    }

    pub fn parse(text: &str) -> Result<Value, String> {
        let mut parser = Parser {
            bytes: text.as_bytes(),
            at: 0,
        };
        let value = parser.value(0)?;
        parser.space();
        if parser.at != parser.bytes.len() {
            return Err("JSON 末尾有多余内容".into());
        }
        Ok(value)
    }

    struct Parser<'a> {
        bytes: &'a [u8],
        at: usize,
    }

    impl Parser<'_> {
        fn space(&mut self) {
            while self.at < self.bytes.len() && self.bytes[self.at].is_ascii_whitespace() {
                self.at += 1;
            }
        }

        fn eat(&mut self, byte: u8) -> Result<(), String> {
            if self.bytes.get(self.at) == Some(&byte) {
                self.at += 1;
                Ok(())
            } else {
                Err(format!("JSON 格式错误（位置 {}）", self.at))
            }
        }

        fn literal(&mut self, word: &str, value: Value) -> Result<Value, String> {
            if self.bytes[self.at..].starts_with(word.as_bytes()) {
                self.at += word.len();
                Ok(value)
            } else {
                Err(format!("JSON 格式错误（位置 {}）", self.at))
            }
        }

        fn value(&mut self, depth: usize) -> Result<Value, String> {
            if depth > 32 {
                return Err("JSON 嵌套过深".into());
            }
            self.space();
            match self.bytes.get(self.at) {
                Some(b'{') => {
                    self.at += 1;
                    let mut items = Vec::new();
                    self.space();
                    if self.bytes.get(self.at) == Some(&b'}') {
                        self.at += 1;
                        return Ok(Value::Object(items));
                    }
                    loop {
                        self.space();
                        let key = self.string()?;
                        self.space();
                        self.eat(b':')?;
                        items.push((key, self.value(depth + 1)?));
                        self.space();
                        match self.bytes.get(self.at) {
                            Some(b',') => self.at += 1,
                            Some(b'}') => {
                                self.at += 1;
                                return Ok(Value::Object(items));
                            }
                            _ => return Err(format!("JSON 格式错误（位置 {}）", self.at)),
                        }
                    }
                }
                Some(b'[') => {
                    self.at += 1;
                    let mut items = Vec::new();
                    self.space();
                    if self.bytes.get(self.at) == Some(&b']') {
                        self.at += 1;
                        return Ok(Value::Array(items));
                    }
                    loop {
                        items.push(self.value(depth + 1)?);
                        self.space();
                        match self.bytes.get(self.at) {
                            Some(b',') => self.at += 1,
                            Some(b']') => {
                                self.at += 1;
                                return Ok(Value::Array(items));
                            }
                            _ => return Err(format!("JSON 格式错误（位置 {}）", self.at)),
                        }
                    }
                }
                Some(b'"') => Ok(Value::String(self.string()?)),
                Some(b't') => self.literal("true", Value::Bool(true)),
                Some(b'f') => self.literal("false", Value::Bool(false)),
                Some(b'n') => self.literal("null", Value::Null),
                Some(b'-' | b'0'..=b'9') => {
                    let start = self.at;
                    while self.at < self.bytes.len()
                        && matches!(
                            self.bytes[self.at],
                            b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9'
                        )
                    {
                        self.at += 1;
                    }
                    std::str::from_utf8(&self.bytes[start..self.at])
                        .ok()
                        .and_then(|text| text.parse().ok())
                        .map(Value::Number)
                        .ok_or_else(|| format!("JSON 数字无效（位置 {start}）"))
                }
                _ => Err(format!("JSON 格式错误（位置 {}）", self.at)),
            }
        }

        fn hex4(&mut self) -> Result<u32, String> {
            let digits = self
                .bytes
                .get(self.at..self.at + 4)
                .and_then(|slice| std::str::from_utf8(slice).ok())
                .and_then(|text| u32::from_str_radix(text, 16).ok())
                .ok_or_else(|| format!("JSON 转义无效（位置 {}）", self.at))?;
            self.at += 4;
            Ok(digits)
        }

        fn string(&mut self) -> Result<String, String> {
            self.eat(b'"')?;
            let mut out: Vec<u8> = Vec::new();
            loop {
                let Some(&byte) = self.bytes.get(self.at) else {
                    return Err("JSON 字符串没有结束".into());
                };
                self.at += 1;
                match byte {
                    b'"' => break,
                    b'\\' => {
                        let Some(&escape) = self.bytes.get(self.at) else {
                            return Err("JSON 字符串没有结束".into());
                        };
                        self.at += 1;
                        let plain = match escape {
                            b'"' => '"',
                            b'\\' => '\\',
                            b'/' => '/',
                            b'b' => '\u{8}',
                            b'f' => '\u{c}',
                            b'n' => '\n',
                            b'r' => '\r',
                            b't' => '\t',
                            b'u' => {
                                let mut code = self.hex4()?;
                                if (0xD800..0xDC00).contains(&code)
                                    && self.bytes[self.at..].starts_with(b"\\u")
                                {
                                    self.at += 2;
                                    let low = self.hex4()?;
                                    if (0xDC00..0xE000).contains(&low) {
                                        code = 0x10000 + ((code - 0xD800) << 10) + (low - 0xDC00);
                                    } else {
                                        code = 0xFFFD;
                                    }
                                }
                                char::from_u32(code).unwrap_or('\u{FFFD}')
                            }
                            _ => return Err(format!("JSON 转义无效（位置 {}）", self.at)),
                        };
                        let mut buffer = [0u8; 4];
                        out.extend_from_slice(plain.encode_utf8(&mut buffer).as_bytes());
                    }
                    byte => out.push(byte),
                }
            }
            String::from_utf8(out).map_err(|_| "JSON 字符串不是有效的 UTF-8".to_string())
        }
    }
}

fn request_body(texts: &[String]) -> String {
    let items: Vec<String> = texts.iter().map(|text| json::quote(text)).collect();
    format!("[{}]", items.join(","))
}

fn parse_response(body: &[u8]) -> Result<Vec<String>, String> {
    let text = std::str::from_utf8(body).map_err(|_| "翻译服务返回了无法识别的内容".to_string())?;
    let value = json::parse(text).map_err(|error| format!("无法解析翻译结果：{error}"))?;
    if let Some(error) = value.get("error") {
        let message = error
            .get("message")
            .and_then(json::Value::as_str)
            .unwrap_or("未知错误");
        return Err(format!("翻译服务返回错误：{message}"));
    }
    let json::Value::Array(items) = &value else {
        return Err("翻译服务返回了意外的内容".into());
    };
    items
        .iter()
        .map(|item| {
            item.get("translations")
                .and_then(|translations| translations.index(0))
                .and_then(|first| first.get("text"))
                .and_then(json::Value::as_str)
                .map(str::to_string)
                .ok_or_else(|| "翻译结果缺少译文".to_string())
        })
        .collect()
}

// ------------------------------------------------------------------- service

fn send(transport: &Transport, texts: &[String], to: &str) -> Result<Vec<String>, String> {
    let body = request_body(texts);
    let url = format!("{TRANSLATE_URL}{to}");
    let (status, response) = transport(
        "POST",
        &url,
        &[
            ("Content-Type", "application/json"),
            ("Accept", "application/json"),
            ("User-Agent", USER_AGENT),
        ],
        Some(body.as_bytes()),
    )
    .map_err(|error| format!("无法连接翻译服务：{error}"))?;
    match status {
        200 => {
            let translated = parse_response(&response)?;
            if translated.len() == texts.len() {
                Ok(translated)
            } else {
                Err("翻译结果的数量与原文不一致".into())
            }
        }
        429 => Err("翻译请求过于频繁，请稍后再试".into()),
        404 | 405 => Err(format!(
            "翻译服务地址已失效（HTTP {status}），微软可能又改了接口，需要更新极限截图"
        )),
        status => {
            let detail = parse_response(&response).err().unwrap_or_default();
            Err(format!("翻译服务返回 HTTP {status}。{detail}"))
        }
    }
}

fn translate_with(
    transport: &Transport,
    texts: &[String],
    to: &str,
) -> Result<Vec<String>, String> {
    let mut out = Vec::with_capacity(texts.len());
    let mut start = 0;
    while start < texts.len() {
        let mut end = start;
        let mut chars = 0;
        while end < texts.len()
            && end - start < BATCH_ITEMS
            && (end == start || chars + texts[end].chars().count() <= BATCH_CHARS)
        {
            chars += texts[end].chars().count();
            end += 1;
        }
        out.extend(send(transport, &texts[start..end], to)?);
        start = end;
    }
    Ok(out)
}

// -------------------------------------------------------------------- blocks

/// A translated paragraph with the colors to draw it in, in the coordinates of the lines.
#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    pub rect: [f32; 4],
    pub rows: usize,
    pub pitch: f32,
    pub text: String,
    /// RGB of the background behind the original text, and of the original text itself.
    pub background: [u8; 3],
    pub foreground: [u8; 3],
}

impl Block {
    /// Move the block, e.g. from the coordinates of a cropped image to those of the screen.
    pub fn shift(&mut self, dx: f32, dy: f32) {
        self.rect = [
            self.rect[0] + dx,
            self.rect[1] + dy,
            self.rect[2] + dx,
            self.rect[3] + dy,
        ];
    }
}

/// Translate the text on `lines` (found in the BGRA image `pixels`). Blocks come back in reading
/// order; text that is already in the target language is left out. Blocks, so call it from a
/// worker thread.
pub fn run(
    transport: &Transport,
    lines: &[TextLine],
    pixels: &[u8],
    width: usize,
    height: usize,
    target: TranslateTarget,
) -> Result<Vec<Block>, String> {
    run_with(transport, lines, pixels, width, height, target)
}

fn run_with(
    transport: &Transport,
    lines: &[TextLine],
    pixels: &[u8],
    width: usize,
    height: usize,
    target: TranslateTarget,
) -> Result<Vec<Block>, String> {
    let paragraphs = group(lines);
    // One request per target language (Auto can need two).
    let mut wanted: Vec<(&'static str, Vec<usize>)> = Vec::new();
    for (index, paragraph) in paragraphs.iter().enumerate() {
        if let Some(code) = target_for(target, &paragraph.text) {
            match wanted.iter_mut().find(|(known, _)| *known == code) {
                Some((_, indices)) => indices.push(index),
                None => wanted.push((code, vec![index])),
            }
        }
    }
    let mut translated: HashMap<usize, String> = HashMap::new();
    for (code, indices) in wanted {
        let texts: Vec<String> = indices
            .iter()
            .map(|&i| paragraphs[i].text.clone())
            .collect();
        for (index, text) in indices
            .into_iter()
            .zip(translate_with(transport, &texts, code)?)
        {
            translated.insert(index, text);
        }
    }
    let mut blocks = Vec::new();
    for (index, paragraph) in paragraphs.iter().enumerate() {
        let Some(text) = translated.remove(&index) else {
            continue;
        };
        let text = text.trim().to_string();
        if text.is_empty() || text.eq_ignore_ascii_case(paragraph.text.trim()) {
            continue;
        }
        let (background, foreground) = sample_colors(pixels, width, height, paragraph.rect);
        blocks.push(Block {
            rect: paragraph.rect,
            rows: paragraph.rows,
            pitch: paragraph.pitch(),
            text,
            background,
            foreground,
        });
    }
    Ok(blocks)
}

// -------------------------------------------------------------------- colors

fn luminance(rgb: [u8; 3]) -> f32 {
    (0.299 * rgb[0] as f32 + 0.587 * rgb[1] as f32 + 0.114 * rgb[2] as f32) / 255.
}

fn distance(a: [u8; 3], b: [u8; 3]) -> u32 {
    a.iter()
        .zip(b)
        .map(|(&x, y)| (x as i32 - y as i32).pow(2) as u32)
        .sum()
}

/// The background behind the text in `rect` (the commonest color just around it) and the color of
/// the text itself (the average of the pixels that differ most from the background), read from a
/// BGRA image. The text color falls back to black or white when it would be hard to read.
pub fn sample_colors(
    bgra: &[u8],
    width: usize,
    height: usize,
    rect: [f32; 4],
) -> ([u8; 3], [u8; 3]) {
    let (w, h) = (width as i32, height as i32);
    if w == 0 || h == 0 || bgra.len() < width * height * 4 {
        return ([255, 255, 255], [0, 0, 0]);
    }
    let pixel = |x: i32, y: i32| -> [u8; 3] {
        let at = (y as usize * width + x as usize) * 4;
        [bgra[at + 2], bgra[at + 1], bgra[at]]
    };
    let x0 = (rect[0].floor() as i32).clamp(0, w - 1);
    let y0 = (rect[1].floor() as i32).clamp(0, h - 1);
    let x1 = (rect[2].ceil() as i32).clamp(x0 + 1, w);
    let y1 = (rect[3].ceil() as i32).clamp(y0 + 1, h);

    // A band two pixels wide, starting one pixel outside the box (or the box's own edge when it
    // touches the image border all the way round).
    let mut ring: Vec<[u8; 3]> = Vec::new();
    for (inner, outer) in [(1, 3), (-1, 1)] {
        let (left, top, right, bottom) = (x0 - outer, y0 - outer, x1 + outer, y1 + outer);
        let (ileft, itop, iright, ibottom) = (x0 - inner, y0 - inner, x1 + inner, y1 + inner);
        for y in top.max(0)..bottom.min(h) {
            for x in left.max(0)..right.min(w) {
                let inside = x >= ileft && x < iright && y >= itop && y < ibottom;
                if !inside {
                    ring.push(pixel(x, y));
                }
            }
        }
        if !ring.is_empty() {
            break;
        }
    }
    let mut counts: HashMap<u16, (u32, [u32; 3])> = HashMap::new();
    for rgb in ring {
        let key = ((rgb[0] >> 3) as u16) << 10 | ((rgb[1] >> 3) as u16) << 5 | (rgb[2] >> 3) as u16;
        let entry = counts.entry(key).or_insert((0, [0; 3]));
        entry.0 += 1;
        for (sum, value) in entry.1.iter_mut().zip(rgb) {
            *sum += value as u32;
        }
    }
    let background = counts
        .values()
        .max_by_key(|(n, _)| *n)
        .map(|(n, sum)| [(sum[0] / n) as u8, (sum[1] / n) as u8, (sum[2] / n) as u8])
        .unwrap_or([255, 255, 255]);

    let mut farthest = 0;
    for y in y0..y1 {
        for x in x0..x1 {
            farthest = farthest.max(distance(pixel(x, y), background));
        }
    }
    let contrast = |bg: [u8; 3]| {
        if luminance(bg) > 0.5 {
            [0, 0, 0]
        } else {
            [255, 255, 255]
        }
    };
    if farthest < 48 * 48 {
        return (background, contrast(background));
    }
    let (mut sum, mut n) = ([0u32; 3], 0u32);
    for y in y0..y1 {
        for x in x0..x1 {
            let rgb = pixel(x, y);
            if distance(rgb, background) as f32 >= farthest as f32 * 0.6 {
                for (total, value) in sum.iter_mut().zip(rgb) {
                    *total += value as u32;
                }
                n += 1;
            }
        }
    }
    let text = [(sum[0] / n) as u8, (sum[1] / n) as u8, (sum[2] / n) as u8];
    if (luminance(text) - luminance(background)).abs() < 0.3 {
        return (background, contrast(background));
    }
    (background, text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    fn line(x0: f32, y0: f32, x1: f32, text: &str, row: usize) -> TextLine {
        let chars: Vec<char> = text.chars().collect();
        let n = chars.len().max(1) as f32;
        let centers: Vec<f32> = (0..chars.len())
            .map(|i| x0 + (x1 - x0) * (i as f32 + 0.5) / n)
            .collect();
        TextLine::from_centers([x0, y0, x1, y0 + 20.], text, &centers, row)
    }

    #[test]
    fn wrapped_rows_become_one_paragraph_and_a_short_title_stays_apart() {
        let lines = [
            line(10., 10., 300., "Settings", 0),
            line(10., 50., 400., "The quick brown fox jumps over", 1),
            line(10., 72., 395., "the lazy dog and keeps running", 2),
            line(10., 94., 200., "until it is tired.", 3),
            line(10., 200., 250., "Next paragraph", 4),
        ];
        let paragraphs = group(&lines);
        let texts: Vec<&str> = paragraphs.iter().map(|p| p.text.as_str()).collect();
        assert_eq!(
            texts,
            [
                "Settings",
                "The quick brown fox jumps over the lazy dog and keeps running until it is tired.",
                "Next paragraph"
            ]
        );
        assert_eq!(paragraphs[1].rows, 3);
        assert_eq!(paragraphs[1].rect, [10., 50., 400., 114.]);
        assert!((paragraphs[1].pitch() - 21.333).abs() < 0.01);
    }

    #[test]
    fn short_menu_items_do_not_merge_and_chinese_joins_without_spaces() {
        let items = [
            line(10., 10., 80., "File", 0),
            line(10., 40., 90., "Edit", 1),
            line(10., 70., 70., "View", 2),
        ];
        assert_eq!(group(&items).len(), 3);
        let chinese = [
            line(10., 10., 200., "这是一段很长的中文说明文字用来", 0),
            line(10., 32., 190., "测试换行以后的拼接。", 1),
        ];
        let paragraphs = group(&chinese);
        assert_eq!(paragraphs.len(), 1);
        assert_eq!(
            paragraphs[0].text,
            "这是一段很长的中文说明文字用来测试换行以后的拼接。"
        );
    }

    #[test]
    fn pieces_of_one_row_join_only_when_close_and_columns_keep_wrapping() {
        let near = [
            line(10., 10., 60., "Hello", 0),
            line(70., 10., 120., "there", 0),
        ];
        assert_eq!(group(&near)[0].text, "Hello there");
        let far = [
            line(10., 10., 60., "Left", 0),
            line(400., 10., 450., "Right", 0),
        ];
        assert_eq!(group(&far).len(), 2);
        // Two columns read row by row: each column still wraps into its own paragraph.
        let columns = [
            line(10., 10., 200., "left column starts here and", 0),
            line(300., 10., 490., "right column starts here and", 0),
            line(10., 32., 190., "keeps going on the left", 1),
            line(300., 32., 480., "keeps going on the right", 1),
        ];
        let texts: Vec<String> = group(&columns).into_iter().map(|p| p.text).collect();
        assert_eq!(
            texts,
            [
                "left column starts here and keeps going on the left",
                "right column starts here and keeps going on the right"
            ]
        );
    }

    #[test]
    fn the_target_language_decides_what_gets_translated() {
        use TranslateTarget::*;
        assert_eq!(target_for(Auto, "Hello world"), Some("zh-Hans"));
        assert_eq!(target_for(Auto, "你好，世界"), Some("en"));
        assert_eq!(target_for(Auto, "こんにちは"), Some("zh-Hans"));
        assert_eq!(target_for(Auto, "12:30 – 45%"), None);
        assert_eq!(target_for(Chinese, "你好，世界"), None);
        assert_eq!(target_for(Chinese, "Hello 你好"), Some("zh-Hans"));
        assert_eq!(target_for(English, "Bonjour"), Some("en"));
        assert_eq!(target_for(Japanese, "こんにちは"), None);
        assert_eq!(target_for(Japanese, "Hello"), Some("ja"));
        assert_eq!(target_for(Korean, "안녕하세요"), None);
        assert_eq!(locale("こんにちは世界"), "ja-jp");
        assert_eq!(locale("안녕"), "ko-kr");
        assert_eq!(locale("你好"), "zh-cn");
        assert_eq!(locale("Hello"), "en-us");
    }

    #[test]
    fn json_round_trips_escapes_and_reads_the_service_reply() {
        let nasty = "a\"b\\c\nd\te\u{1}f 你好 😀";
        let quoted = json::quote(nasty);
        assert_eq!(
            json::parse(&quoted).unwrap(),
            json::Value::String(nasty.into())
        );
        assert_eq!(
            request_body(&["Hi".into(), "x\"y".into()]),
            r#"["Hi","x\"y"]"#
        );
        let reply = r#" [{"detectedLanguage":{"language":"en","score":1.0},
            "translations":[{"text":"\u4f60\u597d \ud83d\ude00","to":"zh-Hans","sentLen":{"srcSentLen":[2]}}]},
            {"translations":[{"text":"世界","to":"zh-Hans"}]}] "#;
        assert_eq!(
            parse_response(reply.as_bytes()).unwrap(),
            ["你好 😀", "世界"]
        );
        let error = r#"{"error":{"code":401000,"message":"The request is not authorized."}}"#;
        assert!(parse_response(error.as_bytes())
            .unwrap_err()
            .contains("not authorized"));
        assert!(parse_response(b"[{").is_err());
        assert!(parse_response(b"{\"a\":1} x").is_err());
        assert!(parse_response(br#"[{"translations":[]}]"#).is_err());
    }

    /// A fake service: it translates by wrapping each text in «», and records the requests.
    struct Fake {
        calls: Cell<usize>,
        requests: RefCell<Vec<(String, String)>>,
    }
    impl Fake {
        fn new() -> Self {
            Self {
                calls: Cell::new(0),
                requests: RefCell::new(Vec::new()),
            }
        }
        fn call(
            &self,
            method: &str,
            url: &str,
            headers: &[(&str, &str)],
            body: Option<&[u8]>,
        ) -> Result<(u32, Vec<u8>), String> {
            assert_eq!(method, "POST");
            assert!(url.starts_with("https://edge.microsoft.com/translate/translatetext?"));
            assert!(!headers
                .iter()
                .any(|(k, _)| k.eq_ignore_ascii_case("authorization")));
            self.calls.set(self.calls.get() + 1);
            let body = std::str::from_utf8(body.unwrap()).unwrap().to_string();
            self.requests
                .borrow_mut()
                .push((url.to_string(), body.clone()));
            let parsed = json::parse(&body).unwrap();
            let mut items = Vec::new();
            let mut index = 0;
            while let Some(item) = parsed.index(index) {
                let text = item.as_str().expect("the body is an array of strings");
                items.push(format!(
                    "{{\"translations\":[{{\"text\":{},\"to\":\"x\"}}]}}",
                    json::quote(&format!("«{text}»"))
                ));
                index += 1;
            }
            Ok((200, format!("[{}]", items.join(",")).into_bytes()))
        }
    }

    #[test]
    fn one_post_without_a_token_returns_the_translations() {
        let fake = Fake::new();
        let transport =
            |m: &str, u: &str, h: &[(&str, &str)], b: Option<&[u8]>| fake.call(m, u, h, b);
        let out = translate_with(&transport, &["Hello".into(), "a\"b".into()], "zh-Hans").unwrap();
        assert_eq!(out, ["«Hello»", "«a\"b»"]);
        let requests = fake.requests.borrow();
        assert_eq!(requests.len(), 1);
        assert_eq!(
            requests[0].0,
            "https://edge.microsoft.com/translate/translatetext?from=&isEnterpriseClient=false&to=zh-Hans"
        );
        assert_eq!(requests[0].1, r#"["Hello","a\"b"]"#);
    }

    #[test]
    fn service_errors_are_explained() {
        let status = |code: u32| {
            move |_: &str, _: &str, _: &[(&str, &str)], _: Option<&[u8]>| Ok((code, Vec::new()))
        };
        assert!(translate_with(&status(404), &["Hi".into()], "en")
            .unwrap_err()
            .contains("已失效"));
        assert!(translate_with(&status(429), &["Hi".into()], "en")
            .unwrap_err()
            .contains("频繁"));
        assert!(translate_with(&status(500), &["Hi".into()], "en")
            .unwrap_err()
            .contains("500"));
        let offline =
            |_: &str, _: &str, _: &[(&str, &str)], _: Option<&[u8]>| Err("断网".to_string());
        assert!(translate_with(&offline, &["Hi".into()], "en")
            .unwrap_err()
            .contains("断网"));
        // A reply with the wrong number of translations is rejected.
        let short = |_: &str, _: &str, _: &[(&str, &str)], _: Option<&[u8]>| {
            Ok((200, br#"[{"translations":[{"text":"x"}]}]"#.to_vec()))
        };
        assert!(translate_with(&short, &["a".into(), "b".into()], "en").is_err());
    }

    #[test]
    fn long_lists_are_sent_in_batches() {
        let fake = Fake::new();
        let transport =
            |m: &str, u: &str, h: &[(&str, &str)], b: Option<&[u8]>| fake.call(m, u, h, b);
        let texts: Vec<String> = (0..95).map(|i| format!("line {i}")).collect();
        let out = translate_with(&transport, &texts, "zh-Hans").unwrap();
        assert_eq!(out.len(), 95);
        assert_eq!(out[94], "«line 94»");
        assert_eq!(fake.calls.get(), 3);
        let big: Vec<String> = vec!["x".repeat(3000), "y".repeat(3000)];
        let before = fake.calls.get();
        translate_with(&transport, &big, "en").unwrap();
        assert_eq!(fake.calls.get() - before, 2);
    }

    fn picture(width: usize, height: usize, background: [u8; 3]) -> Vec<u8> {
        let mut pixels = Vec::new();
        for _ in 0..width * height {
            pixels.extend_from_slice(&[background[2], background[1], background[0], 255]);
        }
        pixels
    }

    fn paint(pixels: &mut [u8], width: usize, [x0, y0, x1, y1]: [usize; 4], rgb: [u8; 3]) {
        for y in y0..y1 {
            for x in x0..x1 {
                let at = (y * width + x) * 4;
                pixels[at..at + 3].copy_from_slice(&[rgb[2], rgb[1], rgb[0]]);
            }
        }
    }

    #[test]
    fn colors_are_read_from_around_and_inside_the_text() {
        let mut dark_on_light = picture(200, 80, [240, 240, 235]);
        paint(&mut dark_on_light, 200, [30, 30, 90, 50], [20, 20, 30]);
        let (background, text) = sample_colors(&dark_on_light, 200, 80, [28., 28., 92., 52.]);
        assert_eq!(background, [240, 240, 235]);
        assert_eq!(text, [20, 20, 30]);

        let mut light_on_dark = picture(200, 80, [30, 34, 48]);
        paint(&mut light_on_dark, 200, [30, 30, 90, 50], [230, 230, 240]);
        let (background, text) = sample_colors(&light_on_dark, 200, 80, [28., 28., 92., 52.]);
        assert_eq!(background, [30, 34, 48]);
        assert_eq!(text, [230, 230, 240]);

        // Text that barely differs from the background falls back to a readable color.
        let mut faint = picture(200, 80, [250, 250, 250]);
        paint(&mut faint, 200, [30, 30, 90, 50], [235, 235, 235]);
        assert_eq!(
            sample_colors(&faint, 200, 80, [28., 28., 92., 52.]).1,
            [0, 0, 0]
        );
        // A box touching the image edge on every side still finds a background, and a
        // degenerate image does not panic.
        let whole = picture(40, 20, [10, 10, 10]);
        assert_eq!(
            sample_colors(&whole, 40, 20, [0., 0., 40., 20.]).0,
            [10, 10, 10]
        );
        assert_eq!(
            sample_colors(&[], 0, 0, [0., 0., 1., 1.]).0,
            [255, 255, 255]
        );
    }

    #[test]
    fn run_translates_paragraphs_and_skips_unchanged_text() {
        let fake = Fake::new();
        let transport =
            |m: &str, u: &str, h: &[(&str, &str)], b: Option<&[u8]>| fake.call(m, u, h, b);
        let mut pixels = picture(500, 200, [250, 250, 250]);
        paint(&mut pixels, 500, [10, 10, 200, 26], [10, 10, 10]);
        let lines = [
            line(10., 10., 200., "Hello world", 0),
            line(10., 100., 200., "你好世界", 1),
            line(10., 150., 100., "2024-01-01", 2),
        ];
        let blocks =
            run_with(&transport, &lines, &pixels, 500, 200, TranslateTarget::Auto).unwrap();
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0].text, "«Hello world»");
        assert_eq!(blocks[1].text, "«你好世界»");
        // Auto sent one request for each direction.
        assert_eq!(fake.calls.get(), 2);
        assert_eq!(blocks[0].background, [250, 250, 250]);
        assert_eq!(blocks[0].foreground, [10, 10, 10]);

        // A reply identical to the source (already in the target language) is dropped.
        let echo = |_: &str, _: &str, _: &[(&str, &str)], b: Option<&[u8]>| {
            let parsed = json::parse(std::str::from_utf8(b.unwrap()).unwrap()).unwrap();
            let text = parsed.index(0).unwrap().as_str().unwrap().to_string();
            Ok((
                200,
                format!(
                    "[{{\"translations\":[{{\"text\":{}}}]}}]",
                    json::quote(&text)
                )
                .into_bytes(),
            ))
        };
        let blocks = run_with(
            &echo,
            &lines[..1],
            &pixels,
            500,
            200,
            TranslateTarget::English,
        )
        .unwrap();
        assert!(blocks.is_empty());
        // Shifting moves the rectangle.
        let mut block = Block {
            rect: [1., 2., 3., 4.],
            rows: 1,
            pitch: 2.,
            text: String::new(),
            background: [0; 3],
            foreground: [0; 3],
        };
        block.shift(10., 20.);
        assert_eq!(block.rect, [11., 22., 13., 24.]);
    }
}
