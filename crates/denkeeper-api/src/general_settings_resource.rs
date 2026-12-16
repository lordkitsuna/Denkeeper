//! [`GeneralSettingsResource`]: upstream's v5 host settings (D56).

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GeneralSettingsResource {
    pub id: i32,
    /// `*` for every address.
    pub bind_address: Option<String>,
    /// 0 when the server listens on a Unix socket only.
    pub port: i32,
    pub ssl_port: i32,
    pub enable_ssl: bool,
    pub launch_browser: bool,
    /// `none`, `basic`, `forms`, `external` or `oidc`.
    pub authentication_method: String,
    /// `enabled`, `disabledForLocalAddresses` or `disabledForLocalhost`.
    pub authentication_required: String,
    pub allowed_hosts: Option<String>,
    pub analytics_enabled: bool,
    pub username: Option<String>,
    pub password: Option<String>,
    pub password_confirmation: Option<String>,
    pub oidc_authority: Option<String>,
    pub oidc_client_id: Option<String>,
    pub oidc_client_secret: Option<String>,
    pub oidc_user_identifier: Option<String>,
    pub oidc_scopes: Option<String>,
    pub log_level: Option<String>,
    pub log_size_limit: i32,
    pub console_log_level: Option<String>,
    pub branch: Option<String>,
    pub api_key: Option<String>,
    pub ssl_cert_path: Option<String>,
    pub ssl_key_path: Option<String>,
    pub ssl_cert_password: Option<String>,
    pub url_base: Option<String>,
    /// Comma-separated networks.
    pub trusted_networks: Option<String>,
    pub instance_name: Option<String>,
    pub application_url: Option<String>,
    pub update_automatically: bool,
    /// `builtIn`, `script`, `external`, `apt` or `docker`.
    pub update_mechanism: String,
    pub update_script_path: Option<String>,
    pub proxy_enabled: bool,
    /// `http`, `socks4` or `socks5`.
    pub proxy_type: String,
    pub proxy_hostname: Option<String>,
    pub proxy_port: i32,
    pub proxy_username: Option<String>,
    pub proxy_password: Option<String>,
    pub proxy_bypass_filter: Option<String>,
    pub proxy_bypass_local_addresses: bool,
    /// `enabled`, `disabledForLocalAddresses` or `disabled`.
    pub certificate_validation: String,
    pub backup_folder: Option<String>,
    pub backup_interval: i32,
    pub backup_retention: i32,
}

impl Default for GeneralSettingsResource {
    /// Upstream's defaults where Denkeeper has nothing of its own.
    fn default() -> Self {
        Self {
            id: 1,
            bind_address: Some("*".to_owned()),
            port: 8989,
            ssl_port: 9898,
            enable_ssl: false,
            launch_browser: false,
            authentication_method: "forms".to_owned(),
            authentication_required: "enabled".to_owned(),
            allowed_hosts: Some(String::new()),
            analytics_enabled: false,
            username: Some(String::new()),
            password: Some(String::new()),
            password_confirmation: Some(String::new()),
            oidc_authority: None,
            oidc_client_id: None,
            oidc_client_secret: None,
            oidc_user_identifier: None,
            oidc_scopes: None,
            log_level: Some("info".to_owned()),
            log_size_limit: 1,
            console_log_level: Some(String::new()),
            branch: Some("main".to_owned()),
            api_key: Some(String::new()),
            ssl_cert_path: Some(String::new()),
            ssl_key_path: Some(String::new()),
            ssl_cert_password: Some(String::new()),
            url_base: Some(String::new()),
            trusted_networks: Some(String::new()),
            instance_name: Some("Sonarr".to_owned()),
            application_url: Some(String::new()),
            update_automatically: false,
            update_mechanism: "external".to_owned(),
            update_script_path: Some(String::new()),
            proxy_enabled: false,
            proxy_type: "http".to_owned(),
            proxy_hostname: Some(String::new()),
            proxy_port: 8080,
            proxy_username: Some(String::new()),
            proxy_password: Some(String::new()),
            proxy_bypass_filter: Some(String::new()),
            proxy_bypass_local_addresses: true,
            certificate_validation: "enabled".to_owned(),
            backup_folder: Some(String::new()),
            backup_interval: 7,
            backup_retention: 28,
        }
    }
}
