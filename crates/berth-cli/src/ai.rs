//! `berth ai`：供应商状态、模型列表、测试连接、key 存取（都在这台机器上做；daemon 转给远程窗口）。

use berth_client::ai::keys::Store;

/// key 存哪：系统钥匙串；测试时 `BERTH_AI_MEMORY_STORE=<目录>` 换成那个目录下的文件（进程间共享）。
pub(crate) fn store() -> Box<dyn Store> {
    match std::env::var_os("BERTH_AI_MEMORY_STORE").filter(|v| !v.is_empty()) {
        Some(dir) => Box::new(FileStore(std::path::PathBuf::from(dir))),
        None => Box::new(berth_client::ai::keys::SystemStore),
    }
}

/// 只给测试用：一个供应商一个文件。
struct FileStore(std::path::PathBuf);

impl Store for FileStore {
    fn get(&self, id: &str) -> Result<Option<String>, String> {
        match std::fs::read_to_string(self.0.join(id)) {
            Ok(k) => Ok(Some(k)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }
    fn set(&self, id: &str, key: &str) -> Result<(), String> {
        std::fs::create_dir_all(&self.0).map_err(|e| e.to_string())?;
        std::fs::write(self.0.join(id), key).map_err(|e| e.to_string())
    }
    fn delete(&self, id: &str) -> Result<(), String> {
        match std::fs::remove_file(self.0.join(id)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
            _ => Ok(()),
        }
    }
}
