use std::path::PathBuf;

/// Where things are: the user's config (what gets riced), and vpaper's own data (backups and
/// the record of original colors) and cache (the palette, for scripts).
#[derive(Clone, Debug)]
pub struct Paths {
    pub home: PathBuf,
    pub config: PathBuf,
    pub data: PathBuf,
    pub cache: PathBuf,
}

impl Paths {
    pub fn from_env() -> Paths {
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"));
        let xdg = |var: &str, default: &str| {
            std::env::var_os(var).map(PathBuf::from).filter(|p| p.is_absolute()).unwrap_or_else(|| home.join(default))
        };
        Paths {
            config: xdg("XDG_CONFIG_HOME", ".config"),
            data: xdg("XDG_DATA_HOME", ".local/share").join("vpaper"),
            cache: xdg("XDG_CACHE_HOME", ".cache").join("vpaper"),
            home,
        }
    }

    #[cfg(test)]
    pub fn for_home(home: PathBuf) -> Paths {
        Paths { config: home.join(".config"), data: home.join(".local/share/vpaper"), cache: home.join(".cache/vpaper"), home }
    }

    pub fn backups(&self) -> PathBuf {
        self.data.join("backups")
    }

    pub fn state(&self) -> PathBuf {
        self.data.join("state.json")
    }

    /// ~/x for showing
    pub fn tilde(&self, p: &std::path::Path) -> String {
        match p.strip_prefix(&self.home) {
            Ok(r) => format!("~/{}", r.display()),
            Err(_) => p.display().to_string(),
        }
    }
}
