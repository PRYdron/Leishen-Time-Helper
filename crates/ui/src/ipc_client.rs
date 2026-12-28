use leishen_shared::ipc::{connect_pipe_client, overlapped_read, overlapped_write_all, pipe_name};
use leishen_shared::protocol::{DaemonEvent, UiCommand};
use std::io::{BufRead, BufReader};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread;
use std::time::Duration;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

pub const WM_IPC_EVENT: u32 = WM_APP + 101;

pub struct IpcBridge {
    cmd_tx: Sender<UiCommand>,
    pub event_rx: Receiver<DaemonEvent>,
    stop: Arc<AtomicBool>,
}

impl IpcBridge {
    pub fn start(notify_hwnd: Arc<std::sync::atomic::AtomicIsize>) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel::<UiCommand>();
        let (ev_tx, ev_rx) = mpsc::channel::<DaemonEvent>();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_clone = stop.clone();

        let _ = thread::Builder::new()
            .name("ui-ipc-client".into())
            .spawn(move || {
                let name = pipe_name();
                let cmd_rx = Arc::new(std::sync::Mutex::new(cmd_rx));

                while !stop_clone.load(Ordering::Relaxed) {
                    let Ok(pipe) = connect_pipe_client(&name, 2000) else {
                        thread::sleep(Duration::from_millis(600));
                        continue;
                    };
                    let raw_addr = pipe.try_clone_raw().0 as usize;
                    let raw = windows::Win32::Foundation::HANDLE(raw_addr as *mut _);
                    let alive = Arc::new(AtomicBool::new(true));

                    if let Ok(mut b) = serde_json::to_vec(&UiCommand::GetSnapshot) {
                        b.push(b'\n');
                        let _ = overlapped_write_all(raw, &b);
                    }

                    let writer_alive = alive.clone();
                    let writer_stop = stop_clone.clone();
                    let writer_rx = cmd_rx.clone();
                    let writer = thread::spawn(move || {
                        let raw_w = windows::Win32::Foundation::HANDLE(raw_addr as *mut _);
                        while writer_alive.load(Ordering::Relaxed)
                            && !writer_stop.load(Ordering::Relaxed)
                        {
                            let next_cmd = {
                                let g = writer_rx.lock().unwrap_or_else(|e| e.into_inner());
                                g.recv_timeout(Duration::from_millis(120)).ok()
                            };
                            if let Some(cmd) = next_cmd {
                                if let Ok(mut bytes) = serde_json::to_vec(&cmd) {
                                    bytes.push(b'\n');
                                    if overlapped_write_all(raw_w, &bytes).is_err() {
                                        writer_alive.store(false, Ordering::SeqCst);
                                        break;
                                    }
                                }
                            }
                        }
                    });

                    struct RawReader(windows::Win32::Foundation::HANDLE);
                    impl std::io::Read for RawReader {
                        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                            overlapped_read(self.0, buf)
                        }
                    }

                    let mut reader = BufReader::new(RawReader(raw));
                    let mut line = String::new();
                    loop {
                        line.clear();
                        match reader.read_line(&mut line) {
                            Ok(0) | Err(_) => break,
                            Ok(_) => {
                                let t = line.trim();
                                if t.is_empty() {
                                    continue;
                                }
                                if let Ok(ev) = serde_json::from_str::<DaemonEvent>(t) {
                                    let _ = ev_tx.send(ev);
                                    let h = notify_hwnd.load(Ordering::SeqCst);
                                    if h != 0 {
                                        unsafe {
                                            let _ = PostMessageW(
                                                HWND(h as *mut _),
                                                WM_IPC_EVENT,
                                                WPARAM(0),
                                                LPARAM(0),
                                            );
                                        }
                                    }
                                }
                            }
                        }
                    }

                    alive.store(false, Ordering::SeqCst);
                    let _ = writer.join();
                    drop(pipe);
                    thread::sleep(Duration::from_millis(400));
                }
            });

        Self {
            cmd_tx,
            event_rx: ev_rx,
            stop,
        }
    }

    pub fn send(&self, cmd: UiCommand) {
        let _ = self.cmd_tx.send(cmd);
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}
