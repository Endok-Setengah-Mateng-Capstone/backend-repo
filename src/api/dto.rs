use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
pub struct LoginReq {
    pub nisn: String,
    pub password: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginRes {
    pub session_token: String,
    pub nisn: String,
    pub name: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TimeRes {
    pub server_now_ms: i64,
}
