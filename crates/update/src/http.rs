//! Downloads through Windows itself, which knows about proxies and which servers to trust.
use std::ffi::c_void;
use std::io;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Networking::WinHttp::{
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE, WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryHeaders, WinHttpReadData,
    WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetTimeouts,
};

struct Handle(*mut c_void);

impl Handle {
    fn new(handle: *mut c_void) -> Result<Self, String> {
        if handle.is_null() { Err(problem()) } else { Ok(Self(handle)) }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: the handle isn't null, came from WinHTTP and is closed once.
        unsafe { WinHttpCloseHandle(self.0) };
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// What went wrong in the last call.
fn problem() -> String {
    match io::Error::last_os_error().raw_os_error().unwrap_or(0) {
        12002 => "GitHub did not answer in time.".into(),
        12007 | 12029 | 12030 => "GitHub can't be reached. Check your internet connection.".into(),
        12175 => "There is no secure connection to GitHub.".into(),
        code => format!("The download failed (error {code})."),
    }
}

/// Passes on what is at an address, piece by piece. Fails if it is more than `most` bytes. Never
/// goes from a secure address to one that isn't, which is what WinHTTP does by default.
pub fn get(address: &str, most: u64, each: &mut dyn FnMut(&[u8]) -> io::Result<()>) -> Result<(), String> {
    let (secure, rest) = match address.split_once("://") {
        Some(("https", rest)) => (true, rest),
        // Only the tests use this.
        Some(("http", rest)) => (false, rest),
        _ => return Err("This is not a web address.".into()),
    };
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    let (host, port) = match host.split_once(':') {
        Some((host, port)) => (host, port.parse().map_err(|_| "This is not a web address.")?),
        None => (host, if secure { 443 } else { 80 }),
    };
    let (host, path, agent, verb) = (wide(host), wide(&format!("/{path}")), wide("SDK-Sweep"), wide("GET"));
    // SAFETY: all strings end in 0 and outlive the calls, every handle is checked, and the ones
    // that depend on others are closed first. Sizes match their buffers.
    unsafe {
        let session =
            Handle::new(WinHttpOpen(agent.as_ptr(), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, null(), null(), 0))?;
        WinHttpSetTimeouts(session.0, 15_000, 15_000, 15_000, 30_000);
        let connection = Handle::new(WinHttpConnect(session.0, host.as_ptr(), port, 0))?;
        let flags = if secure { WINHTTP_FLAG_SECURE } else { 0 };
        let request = Handle::new(WinHttpOpenRequest(
            connection.0,
            verb.as_ptr(),
            path.as_ptr(),
            null(),
            null(),
            null(),
            flags,
        ))?;
        if WinHttpSendRequest(request.0, null(), 0, null(), 0, 0, 0) == 0
            || WinHttpReceiveResponse(request.0, null_mut()) == 0
        {
            return Err(problem());
        }
        let (mut status, mut len) = (0u32, 4u32);
        let query = WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER;
        if WinHttpQueryHeaders(request.0, query, null(), (&raw mut status).cast(), &mut len, null_mut()) == 0 {
            return Err(problem());
        }
        match status {
            200 => {}
            404 => return Err("The latest release on GitHub has no update for this app.".into()),
            _ => return Err(format!("GitHub answered with error {status}.")),
        }
        let (mut buffer, mut total) = (vec![0u8; 64 * 1024], 0u64);
        loop {
            let mut read = 0u32;
            if WinHttpReadData(request.0, buffer.as_mut_ptr().cast(), buffer.len() as u32, &mut read) == 0 {
                return Err(problem());
            }
            if read == 0 {
                return Ok(());
            }
            total += u64::from(read);
            if total > most {
                return Err("The download is larger than it should be.".into());
            }
            each(&buffer[..read as usize]).map_err(|e| format!("The update could not be saved: {e}"))?;
        }
    }
}
