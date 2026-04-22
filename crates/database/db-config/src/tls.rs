#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TlsConfig {
    pub mode: TlsMode,
    pub cert_path: Option<String>,
    pub key_path: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TlsMode {
    Disabled,
    Require,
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
