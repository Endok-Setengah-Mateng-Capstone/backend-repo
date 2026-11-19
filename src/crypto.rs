//! Envelope crypto compatible with the Android client:
//! PBKDF2-HMAC-SHA256 (120k iterations) -> AES-256-GCM, 12-byte IV, 128-bit tag.
use aes_gcm::{aead::Aead, Aes256Gcm, KeyInit, Nonce};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use rand::RngExt;
use serde::{Deserialize, Serialize};

const ITERATIONS: u32 = 120_000;

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Envelope {
    pub exam_id: String,
    pub title: String,
    pub start_at: i64,
    pub end_at: i64,
    pub salt_b64: String,
    pub iterations: u32,
    pub iv_b64: String,
    pub cipher_b64: String,
}

pub struct EnvelopeMeta {
    pub exam_id: String,
    pub title: String,
    pub start_at: i64,
    pub end_at: i64,
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ExamContent {
    pub questions: Vec<QuestionContent>,
    #[serde(default)]
    pub shuffle_questions: bool,
    #[serde(default)]
    pub shuffle_options: bool,
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct QuestionContent {
    pub id: String,
    pub no: i32,
    pub text: String,
    #[serde(rename = "type")]
    pub qtype: QuestionType,
    #[serde(default = "one")]
    pub points: f64,
    pub options: Vec<OptionContent>,
    #[serde(default)]
    pub image_b64: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
pub enum QuestionType {
    SINGLE,
    MULTI,
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
pub struct OptionContent {
    pub id: String,
    pub text: String,
}

fn one() -> f64 {
    1.0
}

#[derive(Debug)]
pub struct CryptoError;

impl std::fmt::Display for CryptoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Token salah atau paket rusak")
    }
}
impl std::error::Error for CryptoError {}

fn cipher(token: &str, salt: &[u8], iterations: u32) -> Aes256Gcm {
    let mut key = [0u8; 32];
    pbkdf2::pbkdf2_hmac::<sha2::Sha256>(token.as_bytes(), salt, iterations, &mut key);
    Aes256Gcm::new(&key.into())
}

pub fn seal(content: &ExamContent, token: &str, meta: EnvelopeMeta) -> Envelope {
    let (mut salt, mut iv) = ([0u8; 16], [0u8; 12]);
    let mut rng = rand::rng();
    rng.fill(&mut salt);
    rng.fill(&mut iv);
    let plain = serde_json::to_vec(content).expect("ExamContent serializes");
    let ct = cipher(token, &salt, ITERATIONS)
        .encrypt(&Nonce::from(iv), plain.as_slice())
        .expect("AES-GCM encrypt");
    Envelope {
        exam_id: meta.exam_id,
        title: meta.title,
        start_at: meta.start_at,
        end_at: meta.end_at,
        salt_b64: B64.encode(salt),
        iterations: ITERATIONS,
        iv_b64: B64.encode(iv),
        cipher_b64: B64.encode(ct),
    }
}

pub fn open(env: &Envelope, token: &str) -> Result<ExamContent, CryptoError> {
    if !(10_000..=1_000_000).contains(&env.iterations) {
        return Err(CryptoError);
    }
    let salt = B64.decode(&env.salt_b64).map_err(|_| CryptoError)?;
    let iv: [u8; 12] = B64
        .decode(&env.iv_b64)
        .map_err(|_| CryptoError)?
        .try_into()
        .map_err(|_| CryptoError)?;
    let ct = B64.decode(&env.cipher_b64).map_err(|_| CryptoError)?;
    let plain = cipher(token, &salt, env.iterations)
        .decrypt(&Nonce::from(iv), ct.as_slice())
        .map_err(|_| CryptoError)?;
    serde_json::from_slice(&plain).map_err(|_| CryptoError)
}
