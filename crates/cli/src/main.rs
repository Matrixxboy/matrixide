//! Headless CLI entrypoint for OpenIDE.

use openide_core::Edition;

/// Returns the active OpenIDE edition compiled into the CLI binary.
#[must_use]
pub const fn active_edition() -> Edition {
    Edition::from_flags(cfg!(feature = "standard"), cfg!(feature = "full"))
}

/// Returns the crate names linked into the current CLI edition.
#[must_use]
pub fn linked_subsystems() -> Vec<&'static str> {
    [
        Some(openide_fs::crate_name()),
        Some(openide_lang::crate_name()),
        #[cfg(feature = "standard")]
        Some(openide_providers::crate_name()),
        #[cfg(feature = "standard")]
        Some(openide_agent::crate_name()),
        #[cfg(feature = "standard")]
        Some(openide_mcp::crate_name()),
        #[cfg(feature = "full")]
        Some(openide_ext_host::crate_name()),
    ]
    .into_iter()
    .flatten()
    .collect()
}

fn main() {
    let edition = active_edition();
    let subsystems = linked_subsystems();
    println!(
        "openide {} ({} edition; subsystems: {})",
        env!("CARGO_PKG_VERSION"),
        edition.as_str(),
        subsystems.join(", ")
    );
}

#[cfg(test)]
mod tests {
    use super::{active_edition, linked_subsystems};

    #[test]
    fn cli_edition_matches_enabled_subsystems() {
        assert_eq!(linked_subsystems(), active_edition().expected_subsystems());
    }
}
