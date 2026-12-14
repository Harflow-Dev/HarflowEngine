use super::*;
pub(super) struct ChildGuard(pub(super) RetainedOwnedChild);
impl Deref for ChildGuard {
    type Target = RetainedOwnedChild;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
impl DerefMut for ChildGuard {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}
impl Drop for ChildGuard {
    fn drop(&mut self) {
        if self.0.try_wait().ok() == Some(hf_domain::process::ProcessExit::Unobserved) {
            let pid = nix::unistd::Pid::from_raw(self.0.pid() as i32);
            let _ = nix::sys::signal::kill(pid, nix::sys::signal::Signal::SIGKILL);
            if self
                .0
                .wait_exit_until(Instant::now() + Duration::from_secs(2), || false)
                .is_err()
            {
                std::process::abort();
            }
        }
    }
}

pub(super) const FIXTURE: &str = r#"
#define _GNU_SOURCE
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>

int main(int argc, char **argv) {
  if (argc < 2) return 20;
  if (!strcmp(argv[1], "launch-test")) {
    if (argc < 3) return 25;
    if (signal(SIGTERM, SIG_IGN) == SIG_ERR) return 26;
    closefrom(3);
    execv(argv[2], &argv[2]);
    return 28;
  }
  if (!strcmp(argv[1], "hold")) { raise(SIGSTOP); return 0; }
  char cwd[4096];
  if (!getcwd(cwd, sizeof(cwd))) return 21;
  struct sigaction term_action;
  sigaction(SIGTERM, NULL, &term_action);
  sigset_t current_mask;
  sigprocmask(SIG_SETMASK, NULL, &current_mask);
  printf("sigterm-default=%d\nsigusr1-blocked=%d\n", term_action.sa_handler == SIG_DFL,
         sigismember(&current_mask, SIGUSR1) == 1);
  printf("cwd=%s\narg1=%s\nenv=%s\ngroup=%d\nbinary=original\n", cwd, argc > 2 ? argv[2] : "", getenv("HF_TEST_VALUE") ?: "", (int)getpgrp());
  FILE *marker = fopen("cwd-identity", "r");
  if (marker) { char identity[64] = {0}; if (fgets(identity, sizeof(identity), marker)) printf("cwd-marker=%s", identity); fclose(marker); }
  DIR *dir = opendir("/proc/self/fd");
  if (!dir) return 22;
  int own = dirfd(dir);
  struct dirent *entry;
  while ((entry = readdir(dir))) {
    char *end = NULL;
    long fd = strtol(entry->d_name, &end, 10);
    if (!entry->d_name[0] || *end || fd < 0 || fd == own) continue;
    char link[64], target[4096];
    snprintf(link, sizeof(link), "/proc/self/fd/%ld", fd);
    ssize_t count = readlink(link, target, sizeof(target)-1);
    if (count < 0) return 23;
    target[count] = 0;
    printf("fd=%ld:%s\n", fd, target);
  }
  closedir(dir);
  if (!strcmp(argv[1], "stdin")) {
    char bytes[256];
    ssize_t count = read(STDIN_FILENO, bytes, sizeof(bytes));
    if (count < 0) return 24;
    printf("stdin=%.*s\n", (int)count, bytes);
  }
  fflush(stdout);
  return 0;
}
"#;

pub(super) struct Fixture {
    pub(super) root: PathBuf,
    pub(super) dir: PathBuf,
    pub(super) executable: PathBuf,
}
impl Fixture {
    pub(super) fn new() -> Self {
        let dir = std::env::temp_dir().join(format!(
            "hf-linux-spawn-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&dir).unwrap();
        let cwd = dir.join("work");
        fs::create_dir(&cwd).unwrap();
        fs::write(cwd.join("cwd-identity"), "original\n").unwrap();
        let source = dir.join("fixture.c");
        let executable = dir.join("fixture");
        std::fs::write(&source, FIXTURE).unwrap();
        let status = Command::new("cc")
            .args(["-std=gnu11", "-O2", "-Wall", "-Werror"])
            .arg(&source)
            .arg("-o")
            .arg(&executable)
            .status()
            .expect("Linux test requires cc");
        assert!(status.success(), "native spawn fixture compilation failed");
        Self {
            root: dir,
            dir: cwd,
            executable,
        }
    }
    pub(super) fn spec(&self, mode: &str, arg: &str) -> SpawnSpec {
        SpawnSpec {
            executable: self.executable.clone(),
            cwd: self.dir.clone(),
            args: vec![mode.into(), arg.into()],
            environment: vec![
                ("HF_TEST_VALUE".into(), "explicit-value".into()),
                ("PATH".into(), "/usr/bin:/bin".into()),
            ],
            capture_limit: 32768,
        }
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

pub(super) fn finish(child: &mut ChildGuard) -> (String, String) {
    child.close_stdin();
    let end = Instant::now() + Duration::from_secs(2);
    loop {
        child.pump(end, 32768).unwrap();
        if child.try_wait().unwrap() != hf_domain::process::ProcessExit::Unobserved {
            break;
        }
        assert!(Instant::now() < end, "native spawn fixture did not exit");
        std::thread::sleep(Duration::from_millis(1));
    }
    child.pump(end, 32768).unwrap();
    let (out, err) = child.take_capture_bytes();
    (
        String::from_utf8(out).unwrap(),
        String::from_utf8(err).unwrap(),
    )
}
