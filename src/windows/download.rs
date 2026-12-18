//! A small HTTPS downloader on top of WinHTTP: it follows the system proxy settings, needs no
//! extra libraries, and checks the SHA-256 of what it fetched.
use crate::sha256::Sha256;
use ::windows::{
    core::{w, Error, PCWSTR},
    Win32::Networking::WinHttp::*,
};
use std::{ffi::c_void, fs::File, io::Write, path::Path};

pub(super) struct Handle(pub(super) *mut c_void);
impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = WinHttpCloseHandle(self.0);
            }
        }
    }
}

pub(super) fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

pub(super) fn failure(what: &str, error: Error) -> String {
    format!("{what}：{}", error.message())
}

/// Download `url` (https only) to `dest`, reporting `(bytes so far, total if known)`. With
/// `sha256`, the file is only kept when its digest matches.
pub fn fetch(
    url: &str,
    dest: &Path,
    sha256: Option<&str>,
    progress: &mut dyn FnMut(u64, Option<u64>),
) -> Result<(), String> {
    let rest = url
        .strip_prefix("https://")
        .ok_or_else(|| "只支持 https 下载地址".to_string())?;
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    let (host, port) = match authority.split_once(':') {
        Some((host, port)) => (host, port.parse::<u16>().map_err(|_| "下载地址无效")?),
        None => (authority, 443),
    };
    let host = wide(host);
    let path = wide(&format!("/{path}"));
    unsafe {
        let session = Handle(WinHttpOpen(
            w!("JShot"),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        ));
        if session.0.is_null() {
            return Err(failure("无法初始化网络", Error::from_win32()));
        }
        let _ = WinHttpSetTimeouts(session.0, 15_000, 15_000, 30_000, 60_000);
        let connection = Handle(WinHttpConnect(session.0, PCWSTR(host.as_ptr()), port, 0));
        if connection.0.is_null() {
            return Err(failure("无法连接服务器", Error::from_win32()));
        }
        let request = Handle(WinHttpOpenRequest(
            connection.0,
            w!("GET"),
            PCWSTR(path.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        ));
        if request.0.is_null() {
            return Err(failure("无法创建请求", Error::from_win32()));
        }
        WinHttpSendRequest(request.0, None, None, 0, 0, 0)
            .map_err(|e| failure("无法发送请求", e))?;
        WinHttpReceiveResponse(request.0, std::ptr::null_mut())
            .map_err(|e| failure("服务器没有响应", e))?;
        let query = |flags: u32| -> Option<u32> {
            let mut value = 0u32;
            let mut size = size_of::<u32>() as u32;
            WinHttpQueryHeaders(
                request.0,
                flags | WINHTTP_QUERY_FLAG_NUMBER,
                PCWSTR::null(),
                Some(&mut value as *mut u32 as *mut c_void),
                &mut size,
                std::ptr::null_mut(),
            )
            .ok()
            .map(|()| value)
        };
        match query(WINHTTP_QUERY_STATUS_CODE) {
            Some(200) => {}
            Some(code) => return Err(format!("服务器返回 HTTP {code}")),
            None => return Err("无法读取服务器的响应状态".to_string()),
        }
        let total = query(WINHTTP_QUERY_CONTENT_LENGTH).map(u64::from);
        let partial = dest.with_extension("part");
        let mut file = File::create(&partial).map_err(|e| format!("无法写入文件：{e}"))?;
        let mut hasher = Sha256::new();
        let mut buffer = vec![0u8; 64 * 1024];
        let mut received = 0u64;
        let outcome = (|| loop {
            let mut read = 0u32;
            WinHttpReadData(
                request.0,
                buffer.as_mut_ptr().cast(),
                buffer.len() as u32,
                &mut read,
            )
            .map_err(|e| failure("下载中断", e))?;
            if read == 0 {
                return Ok(());
            }
            let chunk = &buffer[..read as usize];
            hasher.update(chunk);
            file.write_all(chunk)
                .map_err(|e| format!("无法写入文件：{e}"))?;
            received += u64::from(read);
            progress(received, total);
        })();
        drop(file);
        let verdict = outcome.and_then(|()| match sha256 {
            Some(expected) if !hasher.finish_hex().eq_ignore_ascii_case(expected) => {
                Err("文件校验失败（内容与预期不符）".to_string())
            }
            _ => Ok(()),
        });
        match verdict {
            Ok(()) => std::fs::rename(&partial, dest).map_err(|e| format!("无法保存文件：{e}")),
            Err(error) => {
                let _ = std::fs::remove_file(&partial);
                Err(error)
            }
        }
    }
}
