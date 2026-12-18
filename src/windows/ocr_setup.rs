//! Reading text from screenshots: picks the engine (Windows' own OCR, or the downloadable
//! high-precision PP-OCRv6 models) and manages the download of the latter.
use super::{download, sysocr};
use crate::{
    livetext::TextLine,
    ocr::{self, Frame},
    settings::{self, OcrEngine},
    sha256::Sha256,
};
use ::windows::Win32::{Foundation::*, UI::WindowsAndMessaging::*};
use std::{
    fs,
    io::Read,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        atomic::{AtomicBool, AtomicI32, Ordering},
        Mutex,
    },
};

/// Posted to the app window when a download ends: wparam is 1 on success, 0 on failure.
pub const DONE: u32 = WM_APP + 43;

/// A downloadable archive (a Python wheel, which is a zip) with the files to take out of it.
struct Archive {
    label: &'static str,
    /// Mirrors, tried in order. The archive must match `sha256`.
    urls: &'static [&'static str],
    sha256: &'static str,
    size: u64,
    /// `(path inside the archive, file name to keep, expected SHA-256 of that file)`.
    members: &'static [(&'static str, &'static str, Option<&'static str>)],
}

/// A model that can also be fetched on its own when the archive route fails.
struct Direct {
    name: &'static str,
    urls: &'static [&'static str],
    sha256: &'static str,
}

const RUNTIME_DLL: &str = "onnxruntime.dll";
const DET_SHA256: &str = "090f04abcd9d9a7498bc4ebf677e4cb9bdce1fe4197ddb7e529f1ef44e1ff94f";
const REC_SHA256: &str = "6f327246b50388f3c176ae304bd95767ea6dc0c9ae92153ef8cbe210b3c14884";
const DET_SIZE: u64 = 9_929_594;
const REC_SIZE: u64 = 21_234_383;

// ONNX Runtime ships inside the official Python wheel; only its DLL is taken out of it.
const RUNTIME: Archive = Archive {
    label: "ONNX Runtime",
    urls: &[
        "https://files.pythonhosted.org/packages/a9/3e/27039badc39a1b01628b6b40b1ff1bf4a886e6dfb2f311c483606b7c86f7/onnxruntime-1.32.0-cp312-cp312-win_amd64.whl",
        "https://pypi.tuna.tsinghua.edu.cn/packages/a9/3e/27039badc39a1b01628b6b40b1ff1bf4a886e6dfb2f311c483606b7c86f7/onnxruntime-1.32.0-cp312-cp312-win_amd64.whl",
        "https://mirrors.aliyun.com/pypi/packages/a9/3e/27039badc39a1b01628b6b40b1ff1bf4a886e6dfb2f311c483606b7c86f7/onnxruntime-1.32.0-cp312-cp312-win_amd64.whl",
    ],
    sha256: "efe7456952c243a05a53d5b8732953625144642c2f3989094277f6217f0c0c40",
    size: 16_698_767,
    members: &[("onnxruntime/capi/onnxruntime.dll", RUNTIME_DLL, None)],
};

// RapidOCR's wheel bundles the PP-OCRv6 "small" detection and recognition models (the character
// dictionary is stored inside the recognition model).
const MODELS: Archive = Archive {
    label: "PP-OCRv6 模型",
    urls: &[
        "https://files.pythonhosted.org/packages/95/6b/9867b4316ef83931a631470c9a79145a4f1206866085363b012b7bf58c75/rapidocr-3.10.1-py3-none-any.whl",
        "https://pypi.tuna.tsinghua.edu.cn/packages/95/6b/9867b4316ef83931a631470c9a79145a4f1206866085363b012b7bf58c75/rapidocr-3.10.1-py3-none-any.whl",
        "https://mirrors.aliyun.com/pypi/packages/95/6b/9867b4316ef83931a631470c9a79145a4f1206866085363b012b7bf58c75/rapidocr-3.10.1-py3-none-any.whl",
    ],
    sha256: "2ee479ab844a802aaffb22b8dd3ae05b5a5f73094578cfdd533c16bf8431a31d",
    size: 27_292_350,
    members: &[
        (
            "rapidocr/models/PP-OCRv6_det_small.onnx",
            "det.onnx",
            Some(DET_SHA256),
        ),
        (
            "rapidocr/models/PP-OCRv6_rec_small.onnx",
            "rec.onnx",
            Some(REC_SHA256),
        ),
    ],
};

const DIRECT: [Direct; 2] = [
    Direct {
        name: "det.onnx",
        urls: &["https://www.modelscope.cn/models/RapidAI/RapidOCR/resolve/v3.10.0/onnx/PP-OCRv6/det/PP-OCRv6_det_small.onnx"],
        sha256: DET_SHA256,
    },
    Direct {
        name: "rec.onnx",
        urls: &["https://www.modelscope.cn/models/RapidAI/RapidOCR/resolve/v3.10.0/onnx/PP-OCRv6/rec/PP-OCRv6_rec_small.onnx"],
        sha256: REC_SHA256,
    },
];

/// Roughly how much has to be downloaded, for the menu.
pub const DOWNLOAD_MEGABYTES: u64 = 44;

pub struct Paths {
    pub runtime: PathBuf,
    pub det: PathBuf,
    pub rec: PathBuf,
}

fn directory() -> Option<PathBuf> {
    settings::path().ok()?.parent().map(|dir| dir.join("ocr"))
}

fn paths() -> Option<Paths> {
    let dir = directory()?;
    Some(Paths {
        runtime: dir.join(RUNTIME_DLL),
        det: dir.join("det.onnx"),
        rec: dir.join("rec.onnx"),
    })
}

fn models_complete(paths: &Paths) -> bool {
    let size = |path: &Path| fs::metadata(path).map(|m| m.len()).ok();
    size(&paths.det) == Some(DET_SIZE) && size(&paths.rec) == Some(REC_SIZE)
}

/// Whether the high-precision recognizer is on disk and complete.
pub fn installed() -> bool {
    paths().is_some_and(|paths| paths.runtime.is_file() && models_complete(&paths))
}

static PERCENT: AtomicI32 = AtomicI32::new(-1);
static RUNNING: AtomicBool = AtomicBool::new(false);
static LAST_ERROR: Mutex<String> = Mutex::new(String::new());
static RECOGNIZER: Mutex<Option<ocr::Recognizer>> = Mutex::new(None);

/// The download's progress in percent, while one is running.
pub fn progress() -> Option<u32> {
    u32::try_from(PERCENT.load(Ordering::Relaxed)).ok()
}

/// Why the last download failed.
pub fn last_error() -> String {
    LAST_ERROR
        .lock()
        .map(|error| error.clone())
        .unwrap_or_default()
}

fn set_progress(done: u64, total: u64) {
    PERCENT.store(
        (done * 100 / total.max(1)).min(99) as i32,
        Ordering::Relaxed,
    );
}

fn host(url: &str) -> &str {
    url.strip_prefix("https://")
        .and_then(|rest| rest.split('/').next())
        .unwrap_or(url)
}

fn sha256_of(path: &Path) -> Result<String, String> {
    let mut file = fs::File::open(path).map_err(|e| e.to_string())?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer).map_err(|e| e.to_string())?;
        if read == 0 {
            return Ok(hasher.finish_hex());
        }
        hasher.update(&buffer[..read]);
    }
}

/// Take the wanted files out of a downloaded archive with Windows' own `tar.exe`, which reads zip.
fn unpack(archive_path: &Path, archive: &Archive, dir: &Path) -> Result<(), String> {
    let tar = std::env::var_os("SystemRoot")
        .map(|root| PathBuf::from(root).join("System32").join("tar.exe"))
        .filter(|path| path.is_file())
        .ok_or("找不到 Windows 自带的 tar.exe（需要 Windows 10 1803 或更新版本）")?;
    let scratch = dir.join("unpack");
    let _ = fs::remove_dir_all(&scratch);
    fs::create_dir_all(&scratch).map_err(|e| e.to_string())?;
    let mut command = Command::new(tar);
    command.arg("-xf").arg(archive_path).arg("-C").arg(&scratch);
    for (member, _, _) in archive.members {
        command.arg(member);
    }
    // 0x08000000 is CREATE_NO_WINDOW.
    let output = command
        .creation_flags(0x0800_0000)
        .output()
        .map_err(|e| format!("无法运行 tar.exe：{e}"))?;
    let result = if output.status.success() {
        archive
            .members
            .iter()
            .try_for_each(|(member, name, sha256)| {
                let extracted = scratch.join(member);
                if let Some(expected) = sha256 {
                    if !sha256_of(&extracted)?.eq_ignore_ascii_case(expected) {
                        return Err(format!("{name} 校验失败"));
                    }
                }
                fs::rename(&extracted, dir.join(name)).map_err(|e| e.to_string())
            })
    } else {
        Err(format!(
            "解压失败：{}",
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    };
    let _ = fs::remove_dir_all(&scratch);
    result
}

/// Download an archive from the first mirror that works and take its files out.
fn obtain(archive: &Archive, dir: &Path, finished: u64, total: u64) -> Result<(), String> {
    let temporary = dir.join("download.tmp");
    let mut last = String::new();
    for url in archive.urls {
        let result = download::fetch(url, &temporary, Some(archive.sha256), &mut |done, _| {
            set_progress(finished + done, total)
        });
        match result {
            Ok(()) => {
                let unpacked = unpack(&temporary, archive, dir);
                let _ = fs::remove_file(&temporary);
                return unpacked.map_err(|e| format!("{}：{e}", archive.label));
            }
            Err(error) => {
                let _ = fs::remove_file(&temporary);
                last = format!("{}：{error}", host(url));
            }
        }
    }
    Err(format!("无法下载“{}”。\n{last}", archive.label))
}

/// Fetch the two models one by one (used when the archive could not be downloaded).
fn obtain_direct(dir: &Path) -> Result<(), String> {
    for model in &DIRECT {
        let target = dir.join(model.name);
        if target.is_file() && sha256_of(&target).is_ok_and(|hash| hash == model.sha256) {
            continue;
        }
        let mut last = String::new();
        let fetched = model.urls.iter().any(|url| {
            match download::fetch(url, &target, Some(model.sha256), &mut |_, _| {}) {
                Ok(()) => true,
                Err(error) => {
                    last = format!("{}：{error}", host(url));
                    false
                }
            }
        });
        if !fetched {
            return Err(last);
        }
    }
    Ok(())
}

fn install() -> Result<(), String> {
    let dir = directory().ok_or("无法确定设置文件夹")?;
    fs::create_dir_all(&dir).map_err(|e| format!("无法创建文件夹：{e}"))?;
    let paths = paths().ok_or("无法确定设置文件夹")?;
    let total = RUNTIME.size + MODELS.size;
    if !paths.runtime.is_file() {
        obtain(&RUNTIME, &dir, 0, total)?;
    }
    set_progress(RUNTIME.size, total);
    if !models_complete(&paths) {
        if let Err(archive_error) = obtain(&MODELS, &dir, RUNTIME.size, total) {
            obtain_direct(&dir).map_err(|direct_error| {
                format!("{archive_error}\n备用下载也失败了：{direct_error}")
            })?;
        }
    }
    Ok(())
}

/// Download the high-precision recognizer in the background; [`DONE`] is posted when it ends.
pub fn start(window: HWND) {
    if RUNNING.swap(true, Ordering::SeqCst) {
        return;
    }
    PERCENT.store(0, Ordering::Relaxed);
    let window = window.0 as isize;
    std::thread::spawn(move || {
        let result = install();
        PERCENT.store(-1, Ordering::Relaxed);
        if let Err(error) = &result {
            if let Ok(mut slot) = LAST_ERROR.lock() {
                *slot = error.clone();
            }
        }
        RUNNING.store(false, Ordering::SeqCst);
        unsafe {
            let _ = PostMessageW(
                HWND(window as _),
                DONE,
                WPARAM(usize::from(result.is_ok())),
                LPARAM(0),
            );
        }
    });
}

/// Delete the downloaded recognizer.
pub fn remove() -> Result<(), String> {
    if let Ok(mut slot) = RECOGNIZER.lock() {
        *slot = None;
    }
    match directory() {
        Some(dir) if dir.exists() => fs::remove_dir_all(dir).map_err(|e| e.to_string()),
        _ => Ok(()),
    }
}

fn precise(bgra: &[u8], width: i32, height: i32) -> Result<Vec<TextLine>, String> {
    let paths = paths()
        .filter(|_| installed())
        .ok_or("高精度识别模型尚未下载")?;
    let mut slot = RECOGNIZER.lock().unwrap_or_else(|e| e.into_inner());
    if slot.is_none() {
        *slot = Some(ocr::Recognizer::load(
            &paths.runtime,
            &paths.det,
            &paths.rec,
        )?);
    }
    slot.as_mut().expect("loaded above").recognize(Frame {
        pixels: bgra,
        width: width as usize,
        height: height as usize,
    })
}

/// Recognize the text in a BGRA image with the chosen engine. When the high-precision engine
/// fails, Windows' own OCR steps in and the second value says why. Blocks.
pub fn read_text(
    engine: OcrEngine,
    bgra: &[u8],
    width: i32,
    height: i32,
) -> Result<(Vec<TextLine>, Option<String>), String> {
    if engine == OcrEngine::Precise {
        return match precise(bgra, width, height) {
            Ok(lines) => Ok((lines, None)),
            Err(error) => sysocr::recognize(bgra, width, height)
                .map(|text| {
                    (
                        text,
                        Some(format!("高精度识别不可用（{error}），已改用系统识别")),
                    )
                })
                .map_err(|system| format!("{error}；系统识别也失败：{system}")),
        };
    }
    sysocr::recognize(bgra, width, height).map(|text| (text, None))
}
