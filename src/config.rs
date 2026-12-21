use crate::visitor::strip_generic_args;
use serde::Deserialize;
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnknownMode {
    #[default]
    AssumeNonBlocking,
    AssumeBlocking,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub(crate) enum SummariesSetting {
    Bool(bool),
    String(String),
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AsyncVetConfigFile {
    #[serde(default)]
    pub blocking_functions: Vec<String>,
    #[serde(default)]
    pub blocking_types: Vec<String>,
    #[serde(default)]
    pub boundaries: Vec<String>,
    #[serde(default)]
    pub unknown: Option<UnknownMode>,
    #[serde(default)]
    pub summaries: Option<SummariesSetting>,
    #[serde(default)]
    pub summaries_dir: Option<String>,
}

#[derive(Debug, Clone)]
pub struct AsyncVetConfig {
    pub blocking_functions: Vec<String>,
    pub blocking_types: Vec<String>,
    /// `std::sync` locks, reported by `async_vet_std_lock` unless also listed as blocking functions.
    pub std_lock_functions: Vec<String>,
    /// Tokio APIs that panic on a runtime thread, reported by `async_vet_may_panic`.
    pub panic_functions: Vec<String>,
    pub boundaries: Vec<String>,
    pub unknown_mode: UnknownMode,
    pub summaries_enabled: bool,
    pub summaries_dir: PathBuf,
    pub repo_root: PathBuf,
}

const CONFIG_FILE: &str = "async_vet.toml";

/// Locates `async_vet.toml` for the crate being compiled.
pub fn find_config_file() -> Option<PathBuf> {
    let cwd = std::env::current_dir().ok();
    find_upwards(search_start_dir(), CONFIG_FILE)
        .or_else(|| cwd.as_ref().and_then(|d| find_upwards(d, CONFIG_FILE)))
        .or_else(|| find_upwards(env!("CARGO_MANIFEST_DIR"), CONFIG_FILE))
}

fn search_start_dir() -> PathBuf {
    // Important:
    // - `env!("CARGO_MANIFEST_DIR")` points to the *lint crate* (compile-time).
    // - `std::env::var("CARGO_MANIFEST_DIR")` points to the *target crate being compiled*
    //   (runtime, set by Cargo for the rustc invocation).
    // Prefer runtime `CARGO_MANIFEST_DIR` so we can find `async_vet.toml` in the target repo
    // even when `rustc`'s current working directory is not inside the workspace root.
    std::env::var("CARGO_MANIFEST_DIR")
        .ok()
        .map(PathBuf::from)
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")))
}

impl AsyncVetConfig {
    pub fn load_from_repo_root() -> Result<Self, String> {
        let start_dir = search_start_dir();
        let config_path = find_config_file();

        let repo_root = config_path
            .as_ref()
            .and_then(|p| p.parent())
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| start_dir.clone());

        let mut cfg = match config_path {
            Some(path) => {
                let file = read_toml_file(&path).map_err(|error| {
                    format!(
                        "failed to load async-vet configuration `{}`: {error}",
                        path.display()
                    )
                })?;
                Self::from_file(file).map_err(|error| {
                    format!(
                        "invalid async-vet configuration `{}`: {error}",
                        path.display()
                    )
                })?
            }
            None => Self::default_with_builtins(),
        };
        cfg.repo_root = repo_root.clone();
        if cfg.summaries_dir.as_os_str().is_empty() {
            cfg.summaries_dir = repo_root.join("target/async-vet/summaries");
        } else if cfg.summaries_dir.is_relative() {
            cfg.summaries_dir = repo_root.join(&cfg.summaries_dir);
        }
        cfg.add_builtins();
        Ok(cfg)
    }

    fn from_file(file: AsyncVetConfigFile) -> Result<Self, String> {
        let unknown_mode = file.unknown.unwrap_or_default();

        // Summaries are an opt-in on/off switch.
        // For backward compatibility, accept old string values:
        // - "off", "false", "0", "no" => false
        // - "on", "true", "1", "yes", "both", "export", "import" => true
        let summaries_enabled = match file.summaries {
            None => false,
            Some(SummariesSetting::Bool(b)) => b,
            Some(SummariesSetting::String(s)) => {
                let s = s.trim().to_ascii_lowercase();
                match s.as_str() {
                    "off" | "false" | "0" | "no" => false,
                    "on" | "true" | "1" | "yes" | "both" | "export" | "import" => true,
                    _ => {
                        return Err(format!(
                            "invalid `summaries` value `{s}`; expected a boolean or one of: \
                             on, off, true, false, 1, 0, yes, no, both, export, import"
                        ));
                    }
                }
            }
        };

        let repo_root = PathBuf::new();
        let summaries_dir = file
            .summaries_dir
            .as_deref()
            .map(PathBuf::from)
            .unwrap_or_default();

        // Diagnostics print paths such as `my_crate::Pool::<T>::get`; accept them as written.
        let normalize = |paths: Vec<String>| -> Vec<String> {
            paths.iter().map(|p| strip_generic_args(p)).collect()
        };

        Ok(Self {
            blocking_functions: normalize(file.blocking_functions),
            blocking_types: normalize(file.blocking_types),
            std_lock_functions: vec![],
            panic_functions: vec![],
            boundaries: normalize(file.boundaries),
            unknown_mode,
            summaries_enabled,
            summaries_dir,
            repo_root,
        })
    }

    pub(crate) fn default_with_builtins() -> Self {
        let mut cfg = Self {
            blocking_functions: vec![],
            blocking_types: vec![],
            std_lock_functions: vec![],
            panic_functions: vec![],
            boundaries: vec![],
            unknown_mode: UnknownMode::AssumeNonBlocking,
            summaries_enabled: false,
            summaries_dir: PathBuf::new(),
            repo_root: PathBuf::new(),
        };
        cfg.add_builtins();
        cfg
    }

    fn add_builtins(&mut self) {
        // `fs_err` wraps the same `std::fs` functions; its async `fs_err::tokio` module does not
        // match these paths.
        for fs in ["std::fs", "fs_err"] {
            for function in [
                "read_to_string",
                "read",
                "write",
                "metadata",
                "read_dir",
                "create_dir",
                "create_dir_all",
                "remove_file",
                "remove_dir",
                "remove_dir_all",
                "rename",
                "copy",
                "File::open",
                "File::create",
                "OpenOptions::open",
            ] {
                self.blocking_functions.push(format!("{fs}::{function}"));
            }
        }
        // Each creates, writes, or moves a file or directory.
        for function in [
            "tempfile",
            "tempfile_in",
            "tempdir",
            "tempdir_in",
            "NamedTempFile::new",
            "NamedTempFile::new_in",
            "NamedTempFile::persist",
            "NamedTempFile::persist_noclobber",
            "Builder::tempfile",
            "Builder::tempfile_in",
            "Builder::tempdir",
            "Builder::tempdir_in",
            "TempDir::new",
            "TempDir::new_in",
            "TempDir::close",
        ] {
            self.blocking_functions
                .push(format!("tempfile::{function}"));
        }
        self.blocking_functions.extend([
            "std::thread::sleep".to_string(),
            // std::io trait methods are classified by their concrete receiver type. Treating the
            // trait methods themselves as blocking would incorrectly flag in-memory receivers
            // such as `Vec<u8>` and `Cursor<Vec<u8>>`.
            "std::process::Command::spawn".to_string(),
            "std::process::Command::status".to_string(),
            "std::process::Command::output".to_string(),
            "std::process::Child::wait".to_string(),
            "std::process::Child::wait_with_output".to_string(),
            // Sync networking (connect/accept)
            "std::net::TcpStream::connect".to_string(),
            "std::net::TcpListener::accept".to_string(),
            // Sync primitives. `std::sync` locks are separate, in `std_lock_functions`.
            "std::sync::Condvar::wait".to_string(),
            "std::thread::JoinHandle::join".to_string(),
            "std::sync::mpsc::Receiver::recv".to_string(),
            "std::sync::mpsc::Receiver::recv_timeout".to_string(),
            "std::sync::mpsc::SyncSender::send".to_string(),
            "std::sync::Barrier::wait".to_string(),
            // Executors that run a future to completion on the current thread. Under Tokio these
            // block the worker instead of panicking.
            "futures::executor::block_on".to_string(),
            "futures_executor::block_on".to_string(),
        ]);
        // Channel operations that wait. A plain `send` is left out: it never waits on an unbounded
        // channel, and the type does not say which kind it is.
        for channel in ["crossbeam_channel", "crossbeam::channel", "flume"] {
            for method in [
                "Receiver::recv",
                "Receiver::recv_timeout",
                "Receiver::recv_deadline",
                "Sender::send_timeout",
                "Sender::send_deadline",
            ] {
                self.blocking_functions.push(format!("{channel}::{method}"));
            }
        }

        // A user entry for one of these in `blocking_functions` takes precedence and reports it
        // as blocking.
        self.std_lock_functions.extend([
            "std::sync::Mutex::lock".to_string(),
            "std::sync::RwLock::read".to_string(),
            "std::sync::RwLock::write".to_string(),
        ]);

        // Each calls `block_on` or enters a runtime, which panics on a thread that is already
        // running Tokio tasks (tokio 1.54 `future/block_on.rs`, `runtime/context/runtime.rs`).
        self.panic_functions.extend(
            [
                "tokio::runtime::Runtime::block_on",
                "tokio::runtime::Handle::block_on",
                "tokio::runtime::LocalRuntime::block_on",
                "tokio::task::LocalSet::block_on",
                // A zero timeout returns before the check; see `is_zero_duration`.
                "tokio::runtime::Runtime::shutdown_timeout",
                "tokio::runtime::LocalRuntime::shutdown_timeout",
                "tokio::sync::Mutex::blocking_lock",
                "tokio::sync::Mutex::blocking_lock_owned",
                "tokio::sync::RwLock::blocking_read",
                "tokio::sync::RwLock::blocking_write",
                "tokio::sync::Semaphore::blocking_acquire",
                "tokio::sync::Semaphore::blocking_acquire_many",
                "tokio::sync::Semaphore::blocking_acquire_owned",
                "tokio::sync::Semaphore::blocking_acquire_many_owned",
                "tokio::sync::mpsc::Sender::blocking_send",
                "tokio::sync::mpsc::Receiver::blocking_recv",
                "tokio::sync::mpsc::Receiver::blocking_recv_many",
                "tokio::sync::mpsc::UnboundedReceiver::blocking_recv",
                "tokio::sync::mpsc::UnboundedReceiver::blocking_recv_many",
                "tokio::sync::oneshot::Receiver::blocking_recv",
                "tokio::sync::broadcast::Receiver::blocking_recv",
            ]
            .map(String::from),
        );

        // Types for receiver-type based method matching (configurable).
        self.blocking_types.extend([
            "std::sync::Condvar".to_string(),
            "std::sync::mpsc::Receiver".to_string(),
            "std::sync::Barrier".to_string(),
            "std::thread::JoinHandle".to_string(),
            "std::fs::File".to_string(),
            "fs_err::File".to_string(),
            "tempfile::NamedTempFile".to_string(),
            "std::io::Stdin".to_string(),
            "std::io::StdinLock".to_string(),
            "std::io::Stdout".to_string(),
            "std::io::StdoutLock".to_string(),
            "std::io::Stderr".to_string(),
            "std::io::StderrLock".to_string(),
            "std::net::TcpStream".to_string(),
            "std::net::TcpListener".to_string(),
            "std::process::ChildStdin".to_string(),
            "std::process::ChildStdout".to_string(),
            "std::process::ChildStderr".to_string(),
            "std::os::unix::net::UnixStream".to_string(),
            "std::os::windows::net::UnixStream".to_string(),
        ]);

        self.boundaries.extend([
            "tokio::task::spawn_blocking".to_string(),
            "tokio::task::block_in_place".to_string(),
        ]);

        dedup_in_place(&mut self.blocking_functions);
        dedup_in_place(&mut self.blocking_types);
        dedup_in_place(&mut self.std_lock_functions);
        dedup_in_place(&mut self.panic_functions);
        dedup_in_place(&mut self.boundaries);
    }
}

fn read_toml_file(path: &Path) -> Result<AsyncVetConfigFile, String> {
    let raw = fs::read_to_string(path).map_err(|e| e.to_string())?;
    toml::from_str::<AsyncVetConfigFile>(&raw).map_err(|e| e.to_string())
}

fn find_upwards(start_dir: impl AsRef<Path>, filename: &str) -> Option<PathBuf> {
    let mut cur = PathBuf::from(start_dir.as_ref());
    loop {
        let cand = cur.join(filename);
        if cand.exists() {
            return Some(cand);
        }
        if !cur.pop() {
            return None;
        }
    }
}

fn dedup_in_place(v: &mut Vec<String>) {
    v.sort();
    v.dedup();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_supported_unknown_modes() {
        for (value, expected) in [
            ("assume_non_blocking", UnknownMode::AssumeNonBlocking),
            ("assume_blocking", UnknownMode::AssumeBlocking),
        ] {
            let file =
                toml::from_str::<AsyncVetConfigFile>(&format!(r#"unknown = "{value}""#)).unwrap();
            let cfg = AsyncVetConfig::from_file(file).unwrap();
            assert_eq!(cfg.unknown_mode, expected, "unknown mode: {value}");
        }
    }

    #[test]
    fn reject_unknown_field() {
        let error =
            toml::from_str::<AsyncVetConfigFile>(r#"blocking_funtions = ["crate::blocking_call"]"#)
                .unwrap_err()
                .to_string();
        assert!(
            error.contains("unknown field `blocking_funtions`"),
            "{error}"
        );
    }

    #[test]
    fn reject_invalid_unknown_mode() {
        let error = toml::from_str::<AsyncVetConfigFile>(r#"unknown = "assume_blockng""#)
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("unknown variant `assume_blockng`"),
            "{error}"
        );
        assert!(error.contains("assume_blocking"), "{error}");
        assert!(error.contains("assume_non_blocking"), "{error}");
    }

    #[test]
    fn reject_invalid_summary_mode() {
        let file = toml::from_str::<AsyncVetConfigFile>(r#"summaries = "sometimes""#).unwrap();
        let error = AsyncVetConfig::from_file(file).unwrap_err();
        assert!(error.contains("invalid `summaries` value `sometimes`"));
    }

    #[test]
    fn summaries_are_disabled_by_default() {
        let configured = AsyncVetConfig::from_file(AsyncVetConfigFile::default()).unwrap();
        assert!(!configured.summaries_enabled);

        let unconfigured = AsyncVetConfig::default_with_builtins();
        assert!(!unconfigured.summaries_enabled);
    }

    #[test]
    fn configured_paths_drop_generic_arguments() {
        let file = toml::from_str::<AsyncVetConfigFile>(
            r#"
                blocking_functions = ["my_crate::Pool::<T>::get"]
                blocking_types = ["my_crate::Handle::<T>"]
                boundaries = ["my_crate::Runtime::<R>::offload"]
            "#,
        )
        .unwrap();
        let cfg = AsyncVetConfig::from_file(file).unwrap();
        assert_eq!(cfg.blocking_functions, ["my_crate::Pool::get"]);
        assert_eq!(cfg.blocking_types, ["my_crate::Handle"]);
        assert_eq!(cfg.boundaries, ["my_crate::Runtime::offload"]);
    }

    #[test]
    fn accept_supported_summary_modes() {
        for (value, expected) in [
            ("off", false),
            ("false", false),
            ("0", false),
            ("no", false),
            ("on", true),
            ("true", true),
            ("1", true),
            ("yes", true),
            ("both", true),
            ("export", true),
            ("import", true),
        ] {
            let file = AsyncVetConfigFile {
                summaries: Some(SummariesSetting::String(value.to_string())),
                ..Default::default()
            };
            let cfg = AsyncVetConfig::from_file(file).unwrap();
            assert_eq!(cfg.summaries_enabled, expected, "summary mode: {value}");
        }
    }

    #[test]
    fn reject_malformed_toml() {
        let error = toml::from_str::<AsyncVetConfigFile>("blocking_functions = [")
            .unwrap_err()
            .to_string();
        assert!(error.contains("unclosed array"), "{error}");
    }

    #[test]
    fn includes_common_blocking_io_receiver_types() {
        let cfg = AsyncVetConfig::default_with_builtins();
        for expected in [
            "std::io::Stdin",
            "std::io::StdinLock",
            "std::io::Stdout",
            "std::io::StdoutLock",
            "std::io::Stderr",
            "std::io::StderrLock",
            "std::process::ChildStdin",
            "std::process::ChildStdout",
            "std::process::ChildStderr",
            "std::os::unix::net::UnixStream",
            "std::os::windows::net::UnixStream",
        ] {
            assert!(
                cfg.blocking_types.iter().any(|actual| actual == expected),
                "missing blocking receiver type: {expected}"
            );
        }
    }

    #[test]
    fn std_locks_are_listed_apart_from_blocking_functions() {
        let cfg = AsyncVetConfig::default_with_builtins();
        for lock in [
            "std::sync::Mutex::lock",
            "std::sync::RwLock::read",
            "std::sync::RwLock::write",
        ] {
            assert!(cfg.std_lock_functions.iter().any(|p| p == lock), "{lock}");
            assert!(!cfg.blocking_functions.iter().any(|p| p == lock), "{lock}");
        }
        for ty in ["std::sync::Mutex", "std::sync::RwLock"] {
            assert!(!cfg.blocking_types.iter().any(|p| p == ty), "{ty}");
        }
    }

    #[test]
    fn panic_functions_are_tokio_paths() {
        let cfg = AsyncVetConfig::default_with_builtins();
        assert!(
            cfg.panic_functions
                .iter()
                .any(|p| p == "tokio::runtime::Handle::block_on")
        );
        assert!(cfg.panic_functions.iter().all(|p| p.starts_with("tokio::")));
    }
}
