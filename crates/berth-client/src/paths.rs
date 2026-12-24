//! daemon 的运行目录（socket、锁）与数据目录（SQLite、持有进程副本）。

use std::io;
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Paths {
    pub run_dir: PathBuf,
    pub data_dir: PathBuf,
}

fn env_dir(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

fn home() -> PathBuf {
    env_dir(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).unwrap_or_else(std::env::temp_dir)
}

/// FNV-1a 64 位。
pub fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

impl Paths {
    /// `BERTH_RUN_DIR` / `BERTH_DATA_DIR` 优先（测试用），否则平台默认位置。
    pub fn from_env() -> Paths {
        Paths {
            run_dir: env_dir("BERTH_RUN_DIR").unwrap_or_else(default_run_dir),
            data_dir: env_dir("BERTH_DATA_DIR").unwrap_or_else(default_data_dir),
        }
    }

    /// 运行目录的短哈希：区分不同运行目录（包括测试）下的 daemon 与持有进程。
    pub fn tag(&self) -> String {
        let h = fnv1a(self.run_dir.as_os_str().as_encoded_bytes());
        format!("{:08x}", h as u32)
    }

    pub fn daemon_socket(&self) -> io::Result<String> {
        #[cfg(unix)]
        {
            berth_pty::socket::socket_in(&self.run_dir, "berthd")
        }
        #[cfg(windows)]
        {
            Ok(format!("berthd-{}", self.tag()))
        }
    }

    pub fn holder_id(&self, pane: &str) -> String {
        format!("berthd-{}-{pane}", self.tag())
    }

    pub fn holder_socket(&self, pane: &str) -> io::Result<String> {
        let id = self.holder_id(pane);
        #[cfg(unix)]
        {
            berth_pty::socket::socket_in(&self.run_dir, &id)
        }
        #[cfg(windows)]
        {
            berth_pty::socket::default_socket(&id)
        }
    }

    pub fn db(&self) -> PathBuf {
        self.data_dir.join("berthd.sqlite3")
    }

    pub fn lock_file(&self) -> PathBuf {
        self.run_dir.join("berthd.lock")
    }

    /// 建好两个目录。Unix 上两个都是 0700：运行目录 `socket_in` 会校验；数据目录里有数据库、日志、
    /// 屏幕检查点，别的用户不该读到（已有的也收紧）。
    pub fn ensure(&self) -> io::Result<()> {
        std::fs::create_dir_all(&self.data_dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            // 改不了（别人的目录、只读的盘）不拦着启动。
            let _ =
                std::fs::set_permissions(&self.data_dir, std::fs::Permissions::from_mode(0o700));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            if !self.run_dir.is_dir() {
                std::fs::DirBuilder::new()
                    .recursive(true)
                    .mode(0o700)
                    .create(&self.run_dir)?;
            }
        }
        #[cfg(windows)]
        std::fs::create_dir_all(&self.run_dir)?;
        Ok(())
    }
}

fn default_run_dir() -> PathBuf {
    #[cfg(unix)]
    {
        berth_pty::socket::default_dir()
    }
    #[cfg(windows)]
    {
        local_app_data().join("Berth").join("run")
    }
}

#[cfg(windows)]
fn local_app_data() -> PathBuf {
    env_dir("LOCALAPPDATA").unwrap_or_else(|| home().join("AppData").join("Local"))
}

fn default_data_dir() -> PathBuf {
    if cfg!(target_os = "macos") {
        home().join("Library/Application Support/Berth")
    } else if cfg!(windows) {
        #[cfg(windows)]
        {
            local_app_data().join("Berth")
        }
        #[cfg(not(windows))]
        unreachable!()
    } else {
        env_dir("XDG_DATA_HOME")
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| home().join(".local/share"))
            .join("berth")
    }
}

#[cfg(all(test, unix))]
mod perm_tests {
    #[test]
    fn the_data_dir_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let base = std::env::temp_dir().join(format!("berth-paths-perm-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let p = super::Paths {
            run_dir: base.join("r"),
            data_dir: base.join("d"),
        };
        std::fs::create_dir_all(&p.data_dir).unwrap();
        std::fs::set_permissions(&p.data_dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        p.ensure().unwrap();
        let mode = std::fs::metadata(&p.data_dir).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700, "{mode:o}");
        let _ = std::fs::remove_dir_all(&base);
    }
}
