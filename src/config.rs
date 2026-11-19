#[derive(Clone, Debug)]
pub struct Config {
    pub cookie_secure: bool,
    pub database_url: String,
}

impl Config {
    pub fn from_env() -> Self {
        Self {
            cookie_secure: std::env::var("COOKIE_SECURE").is_ok_and(|v| v == "true"),
            database_url: std::env::var("DATABASE_URL").expect("DATABASE_URL"),
        }
    }
}
