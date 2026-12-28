use std::io::{self, Read, Write};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, LocalFree, ERROR_BROKEN_PIPE, ERROR_IO_PENDING, ERROR_PIPE_BUSY,
    ERROR_PIPE_CONNECTED, GENERIC_READ, GENERIC_WRITE, HANDLE, HLOCAL, INVALID_HANDLE_VALUE,
};
use windows::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FlushFileBuffers, ReadFile, WriteFile, FILE_FLAG_OVERLAPPED,
    FILE_SHARE_NONE, OPEN_EXISTING, PIPE_ACCESS_DUPLEX,
};
use windows::Win32::System::IO::{GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, WaitNamedPipeW, PIPE_READMODE_BYTE,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
};
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::Threading::{CreateEventW, GetCurrentProcessId};

/// Compute per-session, per-user secure pipe name so users on the same machine are isolated.
pub fn pipe_name() -> String {
    let mut session_id = 0u32;
    unsafe {
        let _ = ProcessIdToSessionId(GetCurrentProcessId(), &mut session_id);
    }
    let user = std::env::var("USERNAME").unwrap_or_else(|_| "local".to_string());
    let mut hash: u64 = 0xcbf29ce484222325;
    for b in user.as_bytes() {
        hash ^= *b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!(r"\\.\pipe\LeishenHelperV4_s{}_{:08x}", session_id, (hash & 0xffff_ffff))
}

/// Perform full-duplex safe overlapped read on an `FILE_FLAG_OVERLAPPED` pipe handle.
/// Never deadlocks with concurrent `overlapped_write` on another thread.
pub fn overlapped_read(handle: HANDLE, buf: &mut [u8]) -> io::Result<usize> {
    unsafe {
        let ev = CreateEventW(None, true, false, PCWSTR::null())
            .map_err(|e| io::Error::new(io::ErrorKind::Other, e.to_string()))?;
        let mut ov = OVERLAPPED {
            hEvent: ev,
            ..Default::default()
        };
        let mut transferred = 0u32;
        let res = ReadFile(handle, Some(buf), None, Some(&mut ov));
        let out = match res {
            Ok(()) => {
                if GetOverlappedResult(handle, &ov, &mut transferred, true).is_ok() {
                    Ok(transferred as usize)
                } else {
                    Ok(0)
                }
            }
            Err(_) => {
                let err = GetLastError();
                if err == ERROR_IO_PENDING {
                    if GetOverlappedResult(handle, &ov, &mut transferred, true).is_ok() {
                        Ok(transferred as usize)
                    } else if GetLastError() == ERROR_BROKEN_PIPE {
                        Ok(0)
                    } else {
                        Ok(0)
                    }
                } else if err == ERROR_BROKEN_PIPE {
                    Ok(0)
                } else {
                    Err(io::Error::new(io::ErrorKind::BrokenPipe, format!("ReadFile err {:?}", err)))
                }
            }
        };
        let _ = CloseHandle(ev);
        out
    }
}

/// Perform full-duplex safe overlapped write on an `FILE_FLAG_OVERLAPPED` pipe handle.
pub fn overlapped_write_all(handle: HANDLE, mut data: &[u8]) -> io::Result<()> {
    unsafe {
        let ev = CreateEventW(None, true, false, PCWSTR::null())
            .map_err(|e| io::Error::new(io::ErrorKind::Other, e.to_string()))?;
        let mut result = Ok(());
        while !data.is_empty() {
            let mut ov = OVERLAPPED {
                hEvent: ev,
                ..Default::default()
            };
            let mut transferred = 0u32;
            let res = WriteFile(handle, Some(data), None, Some(&mut ov));
            match res {
                Ok(()) => {
                    if GetOverlappedResult(handle, &ov, &mut transferred, true).is_err()
                        || transferred == 0
                    {
                        result = Err(io::Error::new(io::ErrorKind::BrokenPipe, "WriteFile failed"));
                        break;
                    }
                    data = &data[transferred as usize..];
                }
                Err(_) => {
                    let err = GetLastError();
                    if err == ERROR_IO_PENDING {
                        if GetOverlappedResult(handle, &ov, &mut transferred, true).is_err()
                            || transferred == 0
                        {
                            result = Err(io::Error::new(io::ErrorKind::BrokenPipe, "Overlapped write failed"));
                            break;
                        }
                        data = &data[transferred as usize..];
                    } else {
                        result = Err(io::Error::new(io::ErrorKind::BrokenPipe, format!("WriteFile err {:?}", err)));
                        break;
                    }
                }
            }
        }
        let _ = CloseHandle(ev);
        let _ = FlushFileBuffers(handle);
        result
    }
}

pub struct PipeStream {
    handle: HANDLE,
    is_server: bool,
}

unsafe impl Send for PipeStream {}
unsafe impl Sync for PipeStream {}

impl PipeStream {
    pub fn write_json_line<T: serde::Serialize>(&mut self, value: &T) -> io::Result<()> {
        let mut bytes = serde_json::to_vec(value)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        bytes.push(b'\n');
        overlapped_write_all(self.handle, &bytes)
    }

    pub fn try_clone_raw(&self) -> HANDLE {
        self.handle
    }
}

impl Read for PipeStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        overlapped_read(self.handle, buf)
    }
}

impl Write for PipeStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        overlapped_write_all(self.handle, buf)?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        unsafe {
            let _ = FlushFileBuffers(self.handle);
        }
        Ok(())
    }
}

impl Drop for PipeStream {
    fn drop(&mut self) {
        unsafe {
            if self.is_server {
                let _ = DisconnectNamedPipe(self.handle);
            }
            let _ = CloseHandle(self.handle);
        }
    }
}

/// Creates an overlapped Named Pipe server instance restricted to the current process owner (OW)
/// and SYSTEM (SY), rejecting all remote clients (`PIPE_REJECT_REMOTE_CLIENTS`).
pub fn create_secure_pipe_instance(name: &str) -> io::Result<PipeStream> {
    let wide_name: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    let sddl: Vec<u16> = "D:(A;;GA;;;OW)(A;;GA;;;SY)\0".encode_utf16().collect();
    let mut sd = PSECURITY_DESCRIPTOR::default();

    let handle = unsafe {
        let has_sd = ConvertStringSecurityDescriptorToSecurityDescriptorW(
            PCWSTR(sddl.as_ptr()),
            SDDL_REVISION_1,
            &mut sd,
            None,
        )
        .is_ok();

        let sa = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: if has_sd { sd.0 } else { std::ptr::null_mut() },
            bInheritHandle: false.into(),
        };

        let h = CreateNamedPipeW(
            PCWSTR(wide_name.as_ptr()),
            PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_UNLIMITED_INSTANCES,
            65536,
            65536,
            0,
            if has_sd { Some(&sa) } else { None },
        );

        if has_sd && !sd.0.is_null() {
            let _ = LocalFree(HLOCAL(sd.0));
        }

        h
    };

    if handle == INVALID_HANDLE_VALUE || handle.is_invalid() {
        return Err(io::Error::last_os_error());
    }

    Ok(PipeStream {
        handle,
        is_server: true,
    })
}

pub fn accept_pipe_client(pipe: &PipeStream) -> io::Result<()> {
    unsafe {
        let ev = CreateEventW(None, true, false, PCWSTR::null())
            .map_err(|e| io::Error::new(io::ErrorKind::Other, e.to_string()))?;
        let mut ov = OVERLAPPED {
            hEvent: ev,
            ..Default::default()
        };
        let ok = ConnectNamedPipe(pipe.handle, Some(&mut ov));
        let res = if ok.is_ok() {
            Ok(())
        } else {
            let err = GetLastError();
            if err == ERROR_PIPE_CONNECTED {
                Ok(())
            } else if err == ERROR_IO_PENDING {
                let mut dummy = 0u32;
                if GetOverlappedResult(pipe.handle, &ov, &mut dummy, true).is_ok() {
                    Ok(())
                } else {
                    Err(io::Error::last_os_error())
                }
            } else {
                Err(io::Error::last_os_error())
            }
        };
        let _ = CloseHandle(ev);
        res
    }
}

pub fn connect_pipe_client(name: &str, timeout_ms: u32) -> io::Result<PipeStream> {
    let wide_name: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    let start = std::time::Instant::now();
    loop {
        let h = unsafe {
            CreateFileW(
                PCWSTR(wide_name.as_ptr()),
                GENERIC_READ.0 | GENERIC_WRITE.0,
                FILE_SHARE_NONE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED,
                None,
            )
        };
        match h {
            Ok(handle) if !handle.is_invalid() => {
                return Ok(PipeStream {
                    handle,
                    is_server: false,
                });
            }
            _ => {
                let err = unsafe { GetLastError() };
                if err == ERROR_PIPE_BUSY {
                    unsafe {
                        let _ = WaitNamedPipeW(PCWSTR(wide_name.as_ptr()), 500);
                    }
                }
                if start.elapsed().as_millis() as u32 >= timeout_ms {
                    return Err(io::Error::last_os_error());
                }
                std::thread::sleep(std::time::Duration::from_millis(80));
            }
        }
    }
}
