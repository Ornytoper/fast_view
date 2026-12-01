use url::Url;

use super::types::{
    DiscoveredService, MountHandle, MountOptions, NetworkCredentials, NetworkShare,
};

/// Платформенно-зависимый бэкенд для работы с сетевыми ресурсами.
pub trait NetworkBackend: Send + Sync {
    fn name(&self) -> &'static str;

    fn schemes(&self) -> &[&str];

    /// Подключить ресурс и вернуть локальный mount-point.
    fn mount(
        &self,
        url: &Url,
        creds: NetworkCredentials,
        options: MountOptions,
    ) -> Result<MountHandle, String>;

    /// Отключить ресурс.
    fn unmount(&self, handle: &MountHandle) -> Result<(), String>;

    /// Перечислить шары/ресурсы на сервере (для SMB/AFP и т.п.).
    fn list_shares(
        &self,
        url: &Url,
        creds: &NetworkCredentials,
    ) -> Result<Vec<NetworkShare>, String>;

    /// Компьютеры и сервисы, доступные в текущей сети. Платформы без
    /// обнаружения возвращают пустой список.
    fn discover(&self) -> Result<Vec<DiscoveredService>, String> {
        Ok(Vec::new())
    }
}
