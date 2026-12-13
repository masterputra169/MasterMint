use tracing_subscriber::{fmt, EnvFilter};

pub fn init(env_filter: Option<&str>) {
    let filter = EnvFilter::try_from_env(env_filter.unwrap_or("RUST_LOG"))
        .unwrap_or_else(|_| EnvFilter::new("info"));

    fmt::fmt()
        .with_env_filter(filter)
        .with_target(false)
        .with_thread_ids(true)
        .init();
}

#[cfg(test)]
mod tests {
    #[test]
    fn init_does_not_panic() {
        super::init(Some("RUST_LOG=info"));
    }
}
