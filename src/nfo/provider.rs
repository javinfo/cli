//! Default NFO providers and `--write torrent` override.
//!
//! All 10 API providers in default waterfall order: `fanza`, `dmm`,
//! `javdatabase`, `sextb`, `javlibrary`, `javbus`, `javdb`, `missav`, `dti`,
//! `javarch`. Note that `javbus` and `missav` also return `downloadLinks`
//! magnets alongside `javdb`.

pub const DEFAULT_PROVIDERS: &str = "fanza,dmm";
pub const TORRENT_PROVIDERS: &str = "javdb";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderPlan {
    pub providers: String,
    pub warning: Option<String>,
}

pub fn is_default_nfo_providers(list: &str) -> bool {
    let mut got: Vec<String> = normalize_list(list);
    let mut def: Vec<String> = normalize_list(DEFAULT_PROVIDERS);
    got.sort();
    def.sort();
    got == def
}

pub fn effective_providers(write_torrent: bool, user_list: &str) -> ProviderPlan {
    if write_torrent {
        let ignored = !normalize_list(user_list).is_empty()
            && normalize_list(user_list) != normalize_list(TORRENT_PROVIDERS)
            && !is_default_nfo_providers(user_list);
        let mut warning =
            "warn: --write torrent uses provider javdb — metadata may be incomplete".to_string();
        if ignored {
            warning.push_str(" (--provider ignored)");
        }
        return ProviderPlan {
            providers: TORRENT_PROVIDERS.to_string(),
            warning: Some(warning),
        };
    }

    let list = user_list.trim();
    let providers = if list.is_empty() {
        DEFAULT_PROVIDERS.to_string()
    } else {
        normalize_list(list).join(",")
    };

    if is_default_nfo_providers(&providers) {
        ProviderPlan {
            providers,
            warning: None,
        }
    } else {
        ProviderPlan {
            providers,
            warning: Some(
                "warn: --provider is not fanza,dmm — metadata may be incomplete".into(),
            ),
        }
    }
}

fn normalize_list(list: &str) -> Vec<String> {
    list.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_ascii_lowercase())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_fanza_dmm() {
        let p = effective_providers(false, DEFAULT_PROVIDERS);
        assert_eq!(p.providers, "fanza,dmm");
        assert!(p.warning.is_none());
        assert!(is_default_nfo_providers("dmm,fanza"));
        assert!(effective_providers(false, "dmm, fanza").warning.is_none());
    }

    #[test]
    fn other_provider_warns() {
        let p = effective_providers(false, "missav");
        assert_eq!(p.providers, "missav");
        assert!(p.warning.as_deref().unwrap().contains("incomplete"));
        let p = effective_providers(false, "fanza,dmm,javdb");
        assert!(p.warning.is_some());
    }

    #[test]
    fn torrent_forces_javdb() {
        let p = effective_providers(true, DEFAULT_PROVIDERS);
        assert_eq!(p.providers, "javdb");
        assert!(p.warning.as_deref().unwrap().contains("javdb"));
        let p = effective_providers(true, "fanza,dmm");
        assert!(!p.warning.as_deref().unwrap().contains("ignored"));
        let p = effective_providers(true, "missav");
        assert!(p.warning.as_deref().unwrap().contains("ignored"));
        assert_eq!(p.providers, "javdb");
    }
}
