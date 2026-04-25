#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TlsConfig {
    pub mode: TlsMode,
    pub cert_path: Option<String>,
    pub key_path: Option<String>,
    pub ca_cert_path: Option<String>,
    pub client_auth: TlsClientAuthMode,
    pub cert_reload_interval_secs: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TlsMode {
    Disabled,
    Require,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TlsClientAuthMode {
    Disabled,
    Optional,
    Require,
}

impl TlsClientAuthMode {
    pub(crate) fn from_env_value(value: Option<String>) -> Self {
        match value.as_deref().map(str::trim).map(str::to_ascii_lowercase).as_deref() {
            Some("optional") => Self::Optional,
            Some("require" | "required" | "on" | "true" | "1") => Self::Require,
            _ => Self::Disabled,
        }
    }
}

impl TlsMode {
    pub(crate) fn from_env_values(mode: Option<String>, enabled: Option<String>) -> Self {
        if let Some(mode) = mode {
            return match mode.trim().to_ascii_lowercase().as_str() {
                "disabled" | "off" | "false" | "0" => Self::Disabled,
                "require" | "required" | "on" | "true" | "1" => Self::Require,
                _ => Self::Require,
            };
        }

        match enabled {
            Some(value) if value == "1" || value.eq_ignore_ascii_case("true") => Self::Require,
            _ => Self::Disabled,
        }
    }
}
