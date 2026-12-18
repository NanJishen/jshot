//! Text recognition with the OCR engine that ships with Windows (`Windows.Media.Ocr`).
//! It works offline, needs no download, and uses the OCR languages installed for the user.
use crate::{
    livetext::{is_cjk, TextLine},
    ocr_prep,
};
use ::windows::{
    core::HSTRING,
    Globalization::Language,
    Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap},
    Media::Ocr::{OcrEngine, OcrResult},
    Storage::Streams::DataWriter,
    Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED},
};

const NO_ENGINE: &str = "系统没有可用的文字识别语言。请在 Windows 设置 → 时间和语言 → 语言和区域 中添加中文或英语语言包（需包含“光学字符识别”），或在托盘菜单的“文字识别”里下载高精度识别模型。";

/// The engines to read with. Windows' OCR knows one language per engine: a Chinese engine reads
/// Latin text too, but an English engine misses Chinese text entirely, so Chinese comes first;
/// then the user's own languages, then English (which reads plain English best). At most three.
fn engines() -> Vec<OcrEngine> {
    let mut found: Vec<(String, OcrEngine)> = Vec::new();
    let mut add = |engine: OcrEngine| {
        let tag = engine
            .RecognizerLanguage()
            .and_then(|language| language.LanguageTag())
            .map(|tag| tag.to_string());
        if let Ok(tag) = tag {
            if !found.iter().any(|(known, _)| *known == tag) {
                found.push((tag, engine));
            }
        }
    };
    if let Ok(languages) = OcrEngine::AvailableRecognizerLanguages() {
        for language in languages {
            let chinese = language
                .LanguageTag()
                .is_ok_and(|tag| tag.to_string().starts_with("zh-Hans"));
            if let (true, Ok(engine)) = (chinese, OcrEngine::TryCreateFromLanguage(&language)) {
                add(engine);
                break;
            }
        }
    }
    if let Ok(engine) = OcrEngine::TryCreateFromUserProfileLanguages() {
        add(engine);
    }
    if let Some(engine) = Language::CreateLanguage(&HSTRING::from("en-US"))
        .ok()
        .and_then(|language| OcrEngine::TryCreateFromLanguage(&language).ok())
    {
        add(engine);
    }
    found
        .into_iter()
        .map(|(_, engine)| engine)
        .take(3)
        .collect()
}

/// Recognize the text in a BGRA image, as lines with the position of every character (spread
/// evenly over the word each belongs to). The image is enlarged, padded and, when dark, inverted
/// first, and every available language engine reads it. Blocks, so call it from a worker thread.
pub fn recognize(bgra: &[u8], width: i32, height: i32) -> Result<Vec<TextLine>, String> {
    // Fine if the thread is already initialized, in whatever mode.
    let _ = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
    let engines = engines();
    if engines.is_empty() {
        return Err(NO_ENGINE.to_string());
    }
    let limit = OcrEngine::MaxImageDimension().unwrap_or(2600) as i32;
    if width > limit || height > limit {
        return Err(format!(
            "选区太大：系统文字识别单边最多 {limit} 像素，请缩小选区后重试"
        ));
    }
    let describe = |error: ::windows::core::Error| error.message();
    let prepared = ocr_prep::prepare(bgra, width as usize, height as usize, limit as usize);
    let writer = DataWriter::new().map_err(describe)?;
    writer.WriteBytes(&prepared.pixels).map_err(describe)?;
    let buffer = writer.DetachBuffer().map_err(describe)?;
    let bitmap = SoftwareBitmap::CreateCopyFromBuffer(
        &buffer,
        BitmapPixelFormat::Bgra8,
        prepared.width as i32,
        prepared.height as i32,
    )
    .map_err(describe)?;
    // Start every engine before waiting for any, so they work side by side.
    let operations: Vec<_> = engines
        .iter()
        .map(|engine| engine.RecognizeAsync(&bitmap))
        .collect();
    let mut results = Vec::new();
    let mut failure = None;
    for operation in operations {
        match operation
            .and_then(|operation| operation.get())
            .map_err(describe)
            .and_then(|result| lines_of(&result))
        {
            Ok(lines) => results.push(
                lines
                    .into_iter()
                    .map(|line| prepared.restore(line))
                    .collect(),
            ),
            Err(error) => failure = failure.or(Some(error)),
        }
    }
    if results.is_empty() {
        return Err(failure.unwrap_or_else(|| NO_ENGINE.to_string()));
    }
    Ok(ocr_prep::merge(results))
}

/// The lines of one engine's result, with the position of every character.
fn lines_of(result: &OcrResult) -> Result<Vec<TextLine>, String> {
    let describe = |error: ::windows::core::Error| error.message();
    let ocr_lines = result.Lines().map_err(describe)?;
    let mut lines = Vec::new();
    for row in 0..ocr_lines.Size().map_err(describe)? {
        let words = ocr_lines
            .GetAt(row)
            .map_err(describe)?
            .Words()
            .map_err(describe)?;
        let mut chars: Vec<char> = Vec::new();
        let mut edges: Vec<f32> = Vec::new();
        let mut rect = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        let mut previous_end = 0.;
        for index in 0..words.Size().map_err(describe)? {
            let word = words.GetAt(index).map_err(describe)?;
            let text: Vec<char> = word.Text().map_err(describe)?.to_string().chars().collect();
            let bounds = word.BoundingRect().map_err(describe)?;
            let (x0, x1) = (bounds.X, bounds.X + bounds.Width);
            rect = [
                rect[0].min(x0),
                rect[1].min(bounds.Y),
                rect[2].max(x1),
                rect[3].max(bounds.Y + bounds.Height),
            ];
            if text.is_empty() {
                continue;
            }
            // Words are separated by a space, except between Chinese/Japanese characters, which
            // Windows spaces apart although they are written without spaces.
            if let Some(&last) = chars.last() {
                if !(is_cjk(last) && is_cjk(text[0])) {
                    chars.push(' ');
                    edges.push(previous_end);
                }
            }
            for (offset, &c) in text.iter().enumerate() {
                chars.push(c);
                edges.push(x0 + (x1 - x0) * offset as f32 / text.len() as f32);
            }
            previous_end = x1;
        }
        if chars.is_empty() {
            continue;
        }
        edges.push(previous_end);
        lines.push(TextLine::finish(rect, chars, edges, row as usize));
    }
    Ok(lines)
}
