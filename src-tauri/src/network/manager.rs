use std::collections::HashMap;
use std::sync::Mutex;

use super::backend::NetworkBackend;
use super::types::{
    DiscoveredService, MountHandle, MountOptions, NetworkCredentials, NetworkFavorite, NetworkShare,
};

pub struct NetworkManager {
    backends: Vec<Box<dyn NetworkBackend>>,
    mounts: Mutex<HashMap<String, MountHandle>>,
}

impl Default for NetworkManager {
    fn default() -> Self {
        Self::new()
    }
}

impl NetworkManager {
    #[allow(clippy::vec_init_then_push)]
    pub fn new() -> Self {
        #[cfg_attr(not(target_os = "linux"), allow(unused_mut))]
        let mut backends: Vec<Box<dyn NetworkBackend>> = Vec::new();
        #[cfg(target_os = "linux")]
        backends.push(Box::new(super::gvfs::GvfsBackend));
        #[cfg(target_os = "macos")]
        backends.push(Box::new(super::macos::MacosBackend));
        #[cfg(target_os = "windows")]
        backends.push(Box::new(super::windows::WindowsBackend::default()));
        Self {
            backends,
            mounts: Mutex::new(HashMap::new()),
        }
    }

    pub fn supported_schemes(&self) -> Vec<&str> {
        self.backends
            .iter()
            .flat_map(|b| b.schemes())
            .copied()
            .collect()
    }

    pub fn mount(
        &self,
        url: &str,
        creds: NetworkCredentials,
        options: MountOptions,
    ) -> Result<MountHandle, String> {
        // normalize проверяет схему/хост и отсекает `..` в исходной строке.
        let parsed = super::uri::normalize(url)?;
        let backend = self
            .backends
            .iter()
            .find(|b| b.schemes().contains(&parsed.scheme()))
            .ok_or_else(|| format!("no backend for scheme {}", parsed.scheme()))?;
        let handle = backend.mount(&parsed, creds, options)?;
        self.mounts
            .lock()
            .unwrap()
            .insert(handle.id.clone(), handle.clone());
        Ok(handle)
    }

    pub fn unmount(&self, id: &str) -> Result<(), String> {
        // Сначала берём хендл, не удаляя его: если отмонтирование не удалось,
        // хендл остаётся в карте — пользователь может повторить, а очистка
        // whitelist (commands::network_unmount) не удалит запись о ещё
        // существующем маунте.
        let handle = self
            .mounts
            .lock()
            .unwrap()
            .get(id)
            .cloned()
            .ok_or_else(|| "mount not found".to_string())?;
        let backend = self
            .backends
            .iter()
            .find(|b| b.name() == handle.backend)
            .ok_or_else(|| "backend not found".to_string())?;
        backend.unmount(&handle)?;
        self.mounts.lock().unwrap().remove(id);
        Ok(())
    }

    pub fn get_mount(&self, id: &str) -> Option<MountHandle> {
        self.mounts.lock().unwrap().get(id).cloned()
    }

    pub fn list_mounts(&self) -> Vec<MountHandle> {
        self.mounts.lock().unwrap().values().cloned().collect()
    }

    pub fn list_shares(
        &self,
        url: &str,
        creds: NetworkCredentials,
    ) -> Result<Vec<NetworkShare>, String> {
        let parsed = super::uri::normalize(url)?;
        let backend = self
            .backends
            .iter()
            .find(|b| b.schemes().contains(&parsed.scheme()))
            .ok_or_else(|| format!("no backend for scheme {}", parsed.scheme()))?;
        backend.list_shares(&parsed, &creds)
    }

    /// Компьютеры и сервисы, доступные в текущей сети.
    ///
    /// Один и тот же узел может прийти от DNS-SD и от WSDD с разными
    /// target-uri (порт/регистр): дубликаты по точному URL отбрасываем,
    /// но разные варианты одного хоста оставляем — как в Nautilus.
    pub fn discover(&self) -> Vec<DiscoveredService> {
        let mut seen = std::collections::HashSet::new();
        let mut services = Vec::new();

        for backend in &self.backends {
            match backend.discover() {
                Ok(found) => {
                    for service in found {
                        if seen.insert(service.url.clone()) {
                            services.push(service);
                        }
                    }
                }
                Err(error) => crate::debug_log(&format!(
                    "network discovery ({}) failed: {error}",
                    backend.name()
                )),
            }
        }

        services
    }

    /// Проверяет, что путь находится внутри одного из активных mount-point.
    pub fn is_mounted_path(&self, path: &std::path::Path) -> Option<MountHandle> {
        self.mounts
            .lock()
            .unwrap()
            .values()
            .find(|m| path.starts_with(&m.mount_point))
            .cloned()
    }
}

impl NetworkFavorite {
    pub fn new(display_name: String, url: String) -> Self {
        Self {
            id: uuid_for(&url),
            display_name,
            url,
            username: None,
            domain: None,
            options: MountOptions::default(),
        }
    }
}

fn uuid_for(input: &str) -> String {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    input.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(target_os = "linux")]
    fn supported_schemes_includes_smb() {
        let manager = NetworkManager::new();
        let schemes = manager.supported_schemes();
        assert!(schemes.contains(&"smb"));
    }

    #[test]
    fn unmount_unknown_fails() {
        let manager = NetworkManager::new();
        assert!(manager.unmount("deadbeef").is_err());
    }
}
