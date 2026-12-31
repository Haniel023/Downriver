//! The helper Chrome and Edge start to talk to Downriver. It passes each message on to the
//! app, starting the app if needed, and passes the answer back.

use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use downriver_lib::BACKGROUND;
use downriver_manager::browser::{MAX_MESSAGE, pipe_name};
use serde_json::{Value, json};
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_FILE_NOT_FOUND, ERROR_PIPE_BUSY, HANDLE_FLAG_INHERIT, SetHandleInformation,
};
use windows_sys::Win32::System::Pipes::GetNamedPipeServerProcessId;
use windows_sys::Win32::System::Threading::{
    CREATE_BREAKAWAY_FROM_JOB, DETACHED_PROCESS, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    QueryFullProcessImageNameW,
};

use windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;

fn main() {
    // Ends when the browser closes the connection.
    while let Ok(message) = read_message() {
        let reply = forward(&message)
            .unwrap_or_else(|e| json!({ "ok": false, "error": e, "closed": e == CLOSED }));
        if write_message(&reply).is_err() {
            break;
        }
    }
}

const CLOSED: &str = "Downriver isn't running.";

/// Browsers send a 4-byte length, then JSON.
fn read_message() -> io::Result<Value> {
    let mut stdin = io::stdin().lock();
    let mut length = [0; 4];
    stdin.read_exact(&mut length)?;
    let length = u32::from_ne_bytes(length) as usize;
    if length > MAX_MESSAGE {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut body = vec![0; length];
    stdin.read_exact(&mut body)?;
    Ok(serde_json::from_slice(&body)?)
}

fn write_message(message: &Value) -> io::Result<()> {
    let body = message.to_string();
    let mut stdout = io::stdout().lock();
    stdout.write_all(&(body.len() as u32).to_ne_bytes())?;
    stdout.write_all(body.as_bytes())?;
    stdout.flush()
}

fn forward(message: &Value) -> Result<Value, String> {
    let app = app_path().map_err(|e| e.to_string())?;
    // Checking the connection shouldn't start the app; everything else should.
    let pipe = connect(&app, message["type"] != "ping")?;
    let talk = || -> io::Result<Value> {
        (&pipe).write_all(format!("{message}\n").as_bytes())?;
        let mut line = String::new();
        BufReader::new(&pipe).read_line(&mut line)?;
        Ok(serde_json::from_str(&line)?)
    };
    talk().map_err(|_| "Downriver stopped answering.".into())
}

fn app_path() -> io::Result<PathBuf> {
    std::env::current_exe()?
        .with_file_name("downriver.exe")
        .canonicalize()
}

fn connect(app: &Path, may_start: bool) -> Result<File, String> {
    /// Lets the other side learn who we are, but not act as us.
    const SECURITY_IDENTIFICATION: u32 = 0x0001_0000;
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut started = false;
    loop {
        let pipe = OpenOptions::new()
            .read(true)
            .write(true)
            .security_qos_flags(SECURITY_IDENTIFICATION)
            .open(pipe_name());
        match pipe {
            // Messages carry cookies, so make sure this really is our app.
            Ok(pipe) if server_path(&pipe).as_deref() == Some(app) => return Ok(pipe),
            Ok(_) => {
                return Err(
                    "A different copy of Downriver is running. Quit it and try again.".into(),
                );
            }
            Err(e) if e.raw_os_error() == Some(ERROR_FILE_NOT_FOUND as i32) => {
                if !may_start {
                    return Err(CLOSED.into());
                }
                if !started {
                    start(app).map_err(|e| format!("Couldn't start Downriver: {e}"))?;
                    started = true;
                }
            }
            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) => {}
            Err(e) => return Err(format!("Couldn't reach Downriver: {e}")),
        }
        if Instant::now() > deadline {
            return Err("Downriver took too long to start.".into());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn server_path(pipe: &File) -> Option<PathBuf> {
    let mut buffer = [0u16; 1024];
    let mut length = buffer.len() as u32;
    // SAFETY: the pipe handle stays open for the call, `length` is the buffer's size, and the
    // process handle is closed exactly once.
    let ok = unsafe {
        let mut id = 0;
        if GetNamedPipeServerProcessId(pipe.as_raw_handle(), &mut id) == 0 {
            return None;
        }
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, id);
        if process.is_null() {
            return None;
        }
        // The browser is in front and started us, so we may let the app come forward.
        AllowSetForegroundWindow(id);
        let ok = QueryFullProcessImageNameW(process, 0, buffer.as_mut_ptr(), &mut length);
        CloseHandle(process);
        ok
    };
    if ok == 0 {
        return None;
    }
    PathBuf::from(String::from_utf16_lossy(&buffer[..length as usize]))
        .canonicalize()
        .ok()
}

fn start(app: &Path) -> io::Result<()> {
    // Otherwise the app would inherit, and hold open, the browser's connection to us.
    for handle in [io::stdin().as_raw_handle(), io::stdout().as_raw_handle()] {
        // SAFETY: both are this process's own open handles.
        unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) };
    }
    let launch = |flags| {
        Command::new(app)
            .arg(BACKGROUND)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(flags)
            .spawn()
    };
    // Browsers end everything in the helper's job once they are done with it, so leave it.
    launch(DETACHED_PROCESS | CREATE_BREAKAWAY_FROM_JOB).or_else(|_| launch(DETACHED_PROCESS))?;
    Ok(())
}
