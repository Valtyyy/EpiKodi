//! mpv options set before `mpv_initialize` (ARCHITECTURE §5.1, ADR-0002 rules 2 and 6).

use crate::StartError;

/// Required: mpv reads no user configuration, runs no script, binds no key and
/// never resolves a URL by itself. Startup fails if mpv rejects one of them.
pub const CLOSED_OPTIONS: &[(&str, &str)] = &[
    ("config", "no"),
    ("load-scripts", "no"),
    ("ytdl", "no"),
    ("input-default-bindings", "no"),
    ("input-vo-keyboard", "no"),
    ("osc", "no"),
    // Video only through the render API (ADR-0002): never a window of its own.
    ("vo", "libmpv"),
    ("hwdec", "auto-safe"),
    ("idle", "yes"),
    ("terminal", "no"),
];

/// Built-in scripts that `load-scripts=no` does not cover (it only skips the
/// scripts folder). Best effort: the set depends on the mpv version (0.37 on
/// Ubuntu 24.04 knows only the first three), so an unknown option is skipped.
pub const BUILTIN_SCRIPTS_OFF: &[(&str, &str)] = &[
    ("load-stats-overlay", "no"),
    ("load-console", "no"),
    ("load-auto-profiles", "no"),
    ("load-select", "no"),
    ("load-commands", "no"),
    ("load-positioning", "no"),
];

/// Startup options of the engine.
#[derive(Debug, Clone, Default)]
pub struct MpvOptions {
    /// Extra options, e.g. `ao=null` in tests. Applied before the closed ones,
    /// and may not name any of them.
    pub extra: Vec<(String, String)>,
}

impl MpvOptions {
    pub fn with(mut self, key: &str, value: &str) -> Self {
        self.extra.push((key.into(), value.into()));
        self
    }

    pub(crate) fn check(&self) -> Result<(), StartError> {
        let closed = |key: &str| {
            CLOSED_OPTIONS
                .iter()
                .chain(BUILTIN_SCRIPTS_OFF)
                .any(|(k, _)| *k == key)
        };
        match self.extra.iter().find(|(key, _)| closed(key)) {
            Some((key, _)) => Err(StartError::ClosedOption(key.clone())),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_six_options_of_the_closed_configuration_are_set() {
        for key in [
            "config",
            "load-scripts",
            "ytdl",
            "input-default-bindings",
            "input-vo-keyboard",
            "osc",
        ] {
            assert!(CLOSED_OPTIONS.contains(&(key, "no")), "{key}=no is missing");
        }
        assert!(CLOSED_OPTIONS.contains(&("vo", "libmpv")));
    }

    #[test]
    fn extra_options_cannot_reopen_the_configuration() {
        assert!(MpvOptions::default().with("ao", "null").check().is_ok());
        for key in ["config", "ytdl", "vo", "load-console"] {
            assert!(
                matches!(
                    MpvOptions::default().with(key, "yes").check(),
                    Err(StartError::ClosedOption(k)) if k == key
                ),
                "{key}"
            );
        }
    }
}
