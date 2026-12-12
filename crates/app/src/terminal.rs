//! Shells of the integrated terminal: one pseudo console (ConPTY) per terminal tab, its output read
//! on a thread of its own. Each shell is put in a job object of its own, so closing the tab (or
//! mymux ending, even by a crash) ends the shell and everything it started, by handle and never
//! by process name.

use anyhow::{anyhow, Context, Result};
use portable_pty::{native_pty_system, ChildKiller, CommandBuilder, MasterPty, PtySize};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::{LazyLock, Mutex};

/// What a shell reports.
pub enum TermEvent {
    Output(Vec<u8>),
    /// The shell ended, with its exit code.
    Exit(u32),
}

struct Shell {
    master: Box<dyn MasterPty + Send>,
    writer: Box<dyn Write + Send>,
    killer: Box<dyn ChildKiller + Send + Sync>,
    #[cfg(windows)]
    job: Option<job::Job>,
}

static SHELLS: LazyLock<Mutex<HashMap<String, Shell>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

fn shells() -> std::sync::MutexGuard<'static, HashMap<String, Shell>> {
    SHELLS.lock().unwrap_or_else(|e| e.into_inner())
}

fn on_path(exe: &str) -> Option<PathBuf> {
    std::env::var_os("PATH").and_then(|p| std::env::split_paths(&p).map(|d| d.join(exe)).find(|f| f.is_file()))
}

/// PowerShell 7 if it is installed, else Windows PowerShell (cmd off Windows: $SHELL).
pub fn default_shell() -> String {
    if !cfg!(windows) {
        return std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into());
    }
    if on_path("pwsh.exe").is_some() || std::path::Path::new(r"C:\Program Files\PowerShell\7\pwsh.exe").is_file() {
        "pwsh -NoLogo".into()
    } else {
        "powershell -NoLogo".into()
    }
}

/// Splits a command line into program and arguments ("C:\Program Files\x\bash.exe" --login).
pub fn split_command(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut any = false;
    for c in line.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                any = true;
            }
            c if c.is_whitespace() && !quoted => {
                if any || !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                    any = false;
                }
            }
            c => cur.push(c),
        }
    }
    if any || !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Starts `command` in `cwd` as terminal `id`; its output and exit go to `on_event` (from another thread).
pub fn spawn(id: &str, command: &str, cwd: &str, cols: u16, rows: u16, on_event: impl Fn(TermEvent) + Send + Sync + 'static) -> Result<()> {
    let argv = split_command(command);
    let program = argv.first().ok_or_else(|| anyhow!("empty shell command"))?;
    let pair = native_pty_system().openpty(PtySize { rows: rows.max(2), cols: cols.max(10), pixel_width: 0, pixel_height: 0 })?;
    let mut cmd = CommandBuilder::new(program);
    cmd.args(&argv[1..]);
    if std::path::Path::new(cwd).is_dir() {
        cmd.cwd(cwd);
    }
    cmd.env("TERM", "xterm-256color");
    cmd.env("COLORTERM", "truecolor");
    cmd.env("TERM_PROGRAM", "mymux");
    let mut child = pair.slave.spawn_command(cmd).with_context(|| program.clone())?;
    drop(pair.slave);
    let pid = child.process_id();
    #[cfg(windows)]
    let job = pid.and_then(|p| job::Job::for_process(p).ok());
    let mut reader = pair.master.try_clone_reader()?;
    let writer = pair.master.take_writer()?;
    let killer = child.clone_killer();
    shells().insert(id.to_string(), Shell {
        master: pair.master,
        writer,
        killer,
        #[cfg(windows)]
        job,
    });
    let on_event = std::sync::Arc::new(on_event);
    let out = on_event.clone();
    std::thread::Builder::new().name(format!("pty-read-{id}")).spawn(move || {
        let mut buf = vec![0u8; 16 * 1024];
        loop {
            match reader.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => out(TermEvent::Output(buf[..n].to_vec())),
            }
        }
    })?;
    let tid = id.to_string();
    std::thread::Builder::new().name(format!("pty-wait-{id}")).spawn(move || {
        let code = child.wait().map(|s| s.exit_code()).unwrap_or(1);
        // Closing the pseudo console lets the reader see the end of its pipe.
        shells().remove(&tid);
        on_event(TermEvent::Exit(code));
    })?;
    Ok(())
}

pub fn write(id: &str, data: &[u8]) {
    if let Some(s) = shells().get_mut(id) {
        let _ = s.writer.write_all(data);
        let _ = s.writer.flush();
    }
}

pub fn resize(id: &str, cols: u16, rows: u16) {
    if let Some(s) = shells().get(id) {
        let _ = s.master.resize(PtySize { rows: rows.max(2), cols: cols.max(10), pixel_width: 0, pixel_height: 0 });
    }
}

/// Ends terminal `id`'s shell and everything it started.
pub fn kill(id: &str) {
    let Some(mut s) = shells().remove(id) else { return };
    #[cfg(windows)]
    if let Some(job) = s.job.take() {
        job.terminate();
    }
    let _ = s.killer.kill();
}

/// Ends every shell (the app is closing).
pub fn kill_all() {
    let ids: Vec<String> = shells().keys().cloned().collect();
    for id in ids {
        kill(&id);
    }
}

#[cfg(windows)]
mod job {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject, TerminateJobObject,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_SET_QUOTA, PROCESS_TERMINATE};

    /// A job that ends its processes when it is closed.
    pub struct Job(isize);

    // The handle is only an index into the process's handle table.
    unsafe impl Send for Job {}

    impl Job {
        pub fn for_process(pid: u32) -> windows::core::Result<Job> {
            unsafe {
                let job = CreateJobObjectW(None, None)?;
                let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
                info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                let set = SetInformationJobObject(job, JobObjectExtendedLimitInformation, &info as *const _ as *const _, std::mem::size_of_val(&info) as u32);
                let job = Job(job.0 as isize);
                set?;
                let process = OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, false, pid)?;
                let assigned = AssignProcessToJobObject(job.handle(), process);
                let _ = CloseHandle(process);
                assigned?;
                Ok(job)
            }
        }

        fn handle(&self) -> HANDLE {
            HANDLE(self.0 as *mut _)
        }

        pub fn terminate(self) {
            unsafe {
                let _ = TerminateJobObject(self.handle(), 1);
            }
        }
    }

    impl Drop for Job {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseHandle(self.handle());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_shell_command_lines() {
        assert_eq!(split_command("pwsh -NoLogo"), ["pwsh", "-NoLogo"]);
        assert_eq!(split_command(r#""C:\Program Files\Git\bin\bash.exe" --login -i"#), [r"C:\Program Files\Git\bin\bash.exe", "--login", "-i"]);
        assert_eq!(split_command("  cmd  "), ["cmd"]);
        assert!(split_command("").is_empty());
    }

    /// A real shell in a pseudo console: output arrives, input reaches it, and kill ends it.
    #[cfg(windows)]
    #[test]
    fn runs_and_kills_a_shell() {
        use std::sync::mpsc;
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        let dir = std::env::temp_dir();
        spawn("t1", "cmd.exe /Q /K echo mymux-ready", &dir.to_string_lossy(), 80, 24, move |e| {
            let _ = tx.lock().unwrap().send(e);
        })
        .unwrap();
        let mut seen = String::new();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        while !seen.contains("mymux-ready") && std::time::Instant::now() < deadline {
            if let Ok(TermEvent::Output(b)) = rx.recv_timeout(std::time::Duration::from_millis(200)) {
                // ConPTY asks where the cursor is before it shows anything; xterm.js answers in the app.
                if b.windows(4).any(|w| w == b"\x1b[6n") {
                    write("t1", b"\x1b[1;1R");
                }
                seen.push_str(&String::from_utf8_lossy(&b));
            }
        }
        assert!(seen.contains("mymux-ready"), "{seen:?}");
        write("t1", b"echo second-%COMSPEC:~0,1%\r");
        while !seen.contains("second-") && std::time::Instant::now() < deadline {
            if let Ok(TermEvent::Output(b)) = rx.recv_timeout(std::time::Duration::from_millis(200)) {
                seen.push_str(&String::from_utf8_lossy(&b));
            }
        }
        assert!(seen.contains("second-"));
        resize("t1", 100, 30);
        assert!(shells().get("t1").is_some_and(|s| s.job.is_some()), "the shell runs in its own job");
        kill("t1");
        let mut exited = false;
        while !exited && std::time::Instant::now() < deadline {
            exited = matches!(rx.recv_timeout(std::time::Duration::from_millis(200)), Ok(TermEvent::Exit(_)));
        }
        assert!(exited);
        assert!(!shells().contains_key("t1"));
    }
}
