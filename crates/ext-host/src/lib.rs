//! WebAssembly extension runtime and capability boundary for OpenIDE.

pub use openide_core::Edition;

/// Returns the crate identifier for diagnostics and health checks.
#[must_use]
pub const fn crate_name() -> &'static str {
    "openide-ext-host"
}

#[cfg(test)]
mod tests {
    use super::crate_name;

    #[test]
    fn reports_crate_name() {
        assert_eq!(crate_name(), "openide-ext-host");
    }
}
