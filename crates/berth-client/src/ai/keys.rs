//! 模型 API 的 key：环境变量优先，其次系统钥匙串（macOS Keychain、Windows 凭据管理器、Linux Secret Service）。
//! key 只在这里和真正发请求的地方出现：别处只拿「来源 + 末 4 位」。

use std::collections::HashMap;
use std::sync::Mutex;

use super::catalog::Provider;

/// key 从哪来。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// `ant auth login` 的登录（只有 Claude；由调用方判断）。
    Login,
    Env(&'static str),
    Keychain,
    None,
}

pub trait Store: Send + Sync {
    fn get(&self, id: &str) -> Result<Option<String>, String>;
    fn set(&self, id: &str, key: &str) -> Result<(), String>;
    fn delete(&self, id: &str) -> Result<(), String>;
}

/// 测试用的内存后端。
#[derive(Default)]
pub struct MemoryStore(pub Mutex<HashMap<String, String>>);

impl Store for MemoryStore {
    fn get(&self, id: &str) -> Result<Option<String>, String> {
        Ok(self.0.lock().map_err(|e| e.to_string())?.get(id).cloned())
    }
    fn set(&self, id: &str, key: &str) -> Result<(), String> {
        self.0
            .lock()
            .map_err(|e| e.to_string())?
            .insert(id.to_string(), key.to_string());
        Ok(())
    }
    fn delete(&self, id: &str) -> Result<(), String> {
        self.0.lock().map_err(|e| e.to_string())?.remove(id);
        Ok(())
    }
}

/// 系统钥匙串（service 名 `berth`，账号 = 供应商 id）。只有 `berth` 命令打开 `keychain` 特性：
/// 窗口和 daemon 不链接钥匙串。
#[cfg(feature = "keychain")]
pub struct SystemStore;

#[cfg(feature = "keychain")]
impl SystemStore {
    fn entry(id: &str) -> Result<keyring::Entry, String> {
        keyring::Entry::new("berth", id).map_err(|e| no_store(&e.to_string()))
    }
}

#[cfg(feature = "keychain")]
fn no_store(e: &str) -> String {
    berth_i18n::tr!("这台机器的钥匙串用不了（{e}）：请改用环境变量", e = e).to_string()
}

#[cfg(feature = "keychain")]
impl Store for SystemStore {
    fn get(&self, id: &str) -> Result<Option<String>, String> {
        match Self::entry(id)?.get_password() {
            Ok(k) => Ok(Some(k)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(no_store(&e.to_string())),
        }
    }
    fn set(&self, id: &str, key: &str) -> Result<(), String> {
        Self::entry(id)?
            .set_password(key)
            .map_err(|e| no_store(&e.to_string()))
    }
    fn delete(&self, id: &str) -> Result<(), String> {
        match Self::entry(id)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(no_store(&e.to_string())),
        }
    }
}

/// 环境变量 → 钥匙串。空白的环境变量当没设。
pub fn resolve(
    p: &Provider,
    store: &dyn Store,
    env: &dyn Fn(&str) -> Option<String>,
) -> (Source, Option<String>) {
    for name in p.env {
        if let Some(v) = env(name).filter(|v| !v.trim().is_empty()) {
            return (Source::Env(name), Some(v.trim().to_string()));
        }
    }
    match store.get(p.id) {
        Ok(Some(k)) if !k.is_empty() => (Source::Keychain, Some(k)),
        _ => (Source::None, None),
    }
}

/// 存 key：去掉首尾空白；空的就删掉。
pub fn set_key(store: &dyn Store, id: &str, raw: &str) -> Result<(), String> {
    match raw.trim() {
        "" => store.delete(id),
        k => store.set(id, k),
    }
}

/// 给人看的末 4 位；太短的 key 不露（露 4 位就是大半个）。
pub fn last4(key: &str) -> String {
    let n = key.chars().count();
    match n >= 8 {
        true => key.chars().skip(n - 4).collect(),
        false => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn openai() -> &'static Provider {
        super::super::find("openai").unwrap()
    }

    #[test]
    fn set_trims_and_empty_deletes() {
        let m = MemoryStore::default();
        set_key(&m, "openai", " sk-abc123\n").unwrap();
        assert_eq!(m.get("openai").unwrap().as_deref(), Some("sk-abc123"));
        set_key(&m, "openai", "  ").unwrap();
        assert_eq!(m.get("openai").unwrap(), None);
    }

    #[test]
    fn env_wins_over_keychain_and_blank_env_is_unset() {
        let m = MemoryStore::default();
        m.set("openai", "k").unwrap();
        let env = |n: &str| (n == "OPENAI_API_KEY").then(|| "e".to_string());
        assert_eq!(
            resolve(openai(), &m, &env),
            (Source::Env("OPENAI_API_KEY"), Some("e".into()))
        );
        let blank = |_: &str| Some("  ".to_string());
        assert_eq!(
            resolve(openai(), &m, &blank),
            (Source::Keychain, Some("k".into()))
        );
        let none = |_: &str| None;
        let empty = MemoryStore::default();
        assert_eq!(resolve(openai(), &empty, &none), (Source::None, None));
    }

    #[test]
    fn last4_hides_short_keys() {
        assert_eq!(last4("sk-12345678"), "5678");
        assert_eq!(last4("sk-1234"), "");
    }
}
