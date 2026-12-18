//! A small HTTPS client on top of WinHTTP for short requests (GET or POST with a body): it
//! follows the system proxy settings and needs no extra libraries.
use super::download::{failure, wide, Handle};
use ::windows::{
    core::{Error, PCWSTR},
    Win32::Networking::WinHttp::*,
};
use std::ffi::c_void;

/// Send one request to an https URL and return the HTTP status and the whole response body.
pub fn request(
    method: &str,
    url: &str,
    headers: &[(&str, &str)],
    body: Option<&[u8]>,
) -> Result<(u32, Vec<u8>), String> {
    let rest = url
        .strip_prefix("https://")
        .ok_or_else(|| "只支持 https 地址".to_string())?;
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    let (host, port) = match authority.split_once(':') {
        Some((host, port)) => (host, port.parse::<u16>().map_err(|_| "地址无效")?),
        None => (authority, 443),
    };
    let host = wide(host);
    let path = wide(&format!("/{path}"));
    let verb = wide(method);
    let header_text: String = headers
        .iter()
        .map(|(name, value)| format!("{name}: {value}\r\n"))
        .collect();
    let header_wide: Vec<u16> = header_text.encode_utf16().collect();
    unsafe {
        let session = Handle(WinHttpOpen(
            ::windows::core::w!("JShot"),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        ));
        if session.0.is_null() {
            return Err(failure("无法初始化网络", Error::from_win32()));
        }
        let _ = WinHttpSetTimeouts(session.0, 10_000, 10_000, 20_000, 30_000);
        let connection = Handle(WinHttpConnect(session.0, PCWSTR(host.as_ptr()), port, 0));
        if connection.0.is_null() {
            return Err(failure("无法连接服务器", Error::from_win32()));
        }
        let request = Handle(WinHttpOpenRequest(
            connection.0,
            PCWSTR(verb.as_ptr()),
            PCWSTR(path.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        ));
        if request.0.is_null() {
            return Err(failure("无法创建请求", Error::from_win32()));
        }
        let length = body.map_or(0, |bytes| bytes.len() as u32);
        WinHttpSendRequest(
            request.0,
            if header_wide.is_empty() {
                None
            } else {
                Some(&header_wide)
            },
            body.map(|bytes| bytes.as_ptr().cast::<c_void>()),
            length,
            length,
            0,
        )
        .map_err(|e| failure("无法发送请求", e))?;
        WinHttpReceiveResponse(request.0, std::ptr::null_mut())
            .map_err(|e| failure("服务器没有响应", e))?;
        let mut status = 0u32;
        let mut size = size_of::<u32>() as u32;
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some(&mut status as *mut u32 as *mut c_void),
            &mut size,
            std::ptr::null_mut(),
        )
        .map_err(|e| failure("无法读取服务器的响应状态", e))?;
        let mut data = Vec::new();
        let mut buffer = vec![0u8; 16 * 1024];
        loop {
            let mut read = 0u32;
            WinHttpReadData(
                request.0,
                buffer.as_mut_ptr().cast(),
                buffer.len() as u32,
                &mut read,
            )
            .map_err(|e| failure("读取响应中断", e))?;
            if read == 0 {
                break;
            }
            data.extend_from_slice(&buffer[..read as usize]);
            if data.len() > 4 * 1024 * 1024 {
                return Err("服务器响应过大".to_string());
            }
        }
        Ok((status, data))
    }
}
