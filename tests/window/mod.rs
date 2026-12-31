//! A terminal window for the app, which a test can close.

use std::fs::File;
use std::io::{Error, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, ExitStatus};
use std::time::{Duration, Instant};

pub struct Window {
    /// `None` once it is closed
    terminal: Option<File>,
    app: Child,
    /// Everything the app has shown, with its control characters
    pub screen: String,
}

impl Window {
    pub fn open(command: &mut Command) -> Self {
        let (mut ours, mut its) = (0, 0);
        let mut size = libc::winsize {
            ws_row: 30,
            ws_col: 100,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        let (name, settings) = (std::ptr::null_mut(), std::ptr::null_mut());
        // SAFETY: all pointers are null or outlive the call, and nothing else owns the new files
        let (terminal, its) = unsafe {
            let result = libc::openpty(&mut ours, &mut its, name, settings, &raw mut size);
            assert_eq!(result, 0, "no terminal: {}", Error::last_os_error());
            // With a copy of our end in the app, the window would never close
            libc::fcntl(ours, libc::F_SETFD, libc::FD_CLOEXEC);
            libc::fcntl(ours, libc::F_SETFL, libc::O_NONBLOCK);
            (File::from_raw_fd(ours), File::from_raw_fd(its))
        };
        let its = its.as_raw_fd();
        command.env("TERM", "xterm-256color");
        // SAFETY: login_tty() only makes system calls, which is allowed at this point
        unsafe {
            command.pre_exec(move || match libc::login_tty(its) {
                0 => Ok(()),
                _ => Err(Error::last_os_error()),
            });
        }
        Self {
            terminal: Some(terminal),
            app: command.spawn().unwrap(),
            screen: String::new(),
        }
    }

    pub fn press(&mut self, keys: &str) {
        let mut terminal = self.terminal.as_ref().unwrap();
        terminal.write_all(keys.as_bytes()).unwrap();
    }

    /// Waits for something that the app shows or does.
    pub fn wait_until(&mut self, done: impl Fn(&str) -> bool) {
        let started = Instant::now();
        while !done(&self.screen) {
            let waited = started.elapsed();
            assert!(waited < Duration::from_secs(20), "{:?}", self.screen);
            self.read();
        }
    }

    pub fn close(&mut self) -> ExitStatus {
        self.terminal = None;
        self.wait()
    }

    /// Ends the app like the command `kill` does. Its window stays open.
    pub fn kill(&mut self) -> ExitStatus {
        // SAFETY: kill() has no memory-safety requirements
        unsafe { libc::kill(self.app.id() as i32, libc::SIGTERM) };
        self.wait()
    }

    fn wait(&mut self) -> ExitStatus {
        let started = Instant::now();
        loop {
            let status = self.app.try_wait().unwrap();
            self.read();
            if let Some(status) = status {
                return status;
            }
            let waited = started.elapsed();
            assert!(waited < Duration::from_secs(20), "the app does not end");
        }
    }

    /// Without this, the app would soon wait for somebody to read what it shows.
    fn read(&mut self) {
        let mut buffer = [0; 8192];
        while let Some(Ok(length @ 1..)) = self.terminal.as_ref().map(|mut t| t.read(&mut buffer)) {
            let text = String::from_utf8_lossy(&buffer[..length]);
            self.screen.push_str(&text);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        let _ = self.app.kill();
        let _ = self.app.wait();
    }
}
