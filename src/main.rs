use backend::{build_app, Config};

#[tokio::main]
async fn main() {
    // Minimal .env loader (no dependency); real env vars win.
    if let Ok(s) = std::fs::read_to_string(".env") {
        for (k, v) in s.lines().filter_map(|l| l.split_once('=')) {
            if std::env::var(k).is_err() {
                std::env::set_var(k, v);
            }
        }
    }
    let cfg = Config::from_env();
    let pool = sqlx::PgPool::connect(&cfg.database_url)
        .await
        .expect("db connect");
    sqlx::migrate!().run(&pool).await.expect("migrate");
    if let (Ok(u), Ok(p)) = (
        std::env::var("ADMIN_USERNAME"),
        std::env::var("ADMIN_PASSWORD"),
    ) {
        backend::guru::auth::seed_admin(&pool, &u, &p)
            .await
            .expect("seed admin");
    }
    let addr = std::env::var("BIND_ADDR").unwrap_or_else(|_| "0.0.0.0:3000".into());
    let listener = tokio::net::TcpListener::bind(&addr).await.expect("bind");
    axum::serve(listener, build_app(pool, cfg))
        .await
        .expect("serve");
}
