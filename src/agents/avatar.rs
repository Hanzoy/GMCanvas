use super::{
    account::{codex_request, probe_command},
    Agent,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use image::{imageops::FilterType, ImageFormat, ImageReader, RgbaImage};
use reqwest::{redirect::Policy, Client, Url};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{fs, future::Future, io::Cursor, path::PathBuf, time::Duration};

const CHATGPT_PROFILE: &str = "https://chatgpt.com/backend-api/me";
const FRESH_FOR: Duration = Duration::from_secs(3600);
const USER_AGENT: &str = concat!("GMCanvas/", env!("CARGO_PKG_VERSION"));
const MAX_BYTES: usize = 8 * 1024 * 1024;

#[derive(Clone, PartialEq, Eq)]
pub(crate) enum Source {
    ChatGpt,
    Picture(Url),
}

impl Source {
    pub(super) fn from_url(value: &str) -> Option<Self> {
        picture_url(value).map(Self::Picture)
    }

    pub(crate) async fn load(
        self,
        executable: PathBuf,
        home: Option<PathBuf>,
        email: Option<String>,
        force: bool,
    ) -> Result<Option<RgbaImage>, String> {
        let result = match self {
            Self::ChatGpt => chatgpt(executable, home, email.as_deref(), force).await,
            Self::Picture(url) => {
                cached(url.as_str(), force, async {
                    download(&url).await.map(Some)
                })
                .await
            }
        };
        result.map_err(|()| "暂时无法读取头像".to_owned())
    }
}

async fn chatgpt(
    executable: PathBuf,
    home: Option<PathBuf>,
    email: Option<&str>,
    force: bool,
) -> Result<Option<RgbaImage>, ()> {
    // Ask the CLI for this profile's current login, including when it uses the system keychain.
    let command = probe_command(&executable, &Agent::Codex, home.as_deref());
    let reply = tokio::time::timeout(
        Duration::from_secs(8),
        codex_request(
            command,
            "getAuthStatus",
            json!({"includeToken": true, "refreshToken": false}),
        ),
    )
    .await
    .map_err(|_| ())?
    .map_err(|_| ())?;
    let auth = &reply["result"];
    if !matches!(
        auth["authMethod"].as_str(),
        Some("chatgpt" | "chatgptAuthTokens")
    ) {
        return Err(());
    }
    let token = auth["authToken"].as_str().ok_or(())?;
    let payload = token.split('.').nth(1).ok_or(())?;
    let claims: Value = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(payload).map_err(|_| ())?)
        .map_err(|_| ())?;
    let identity = &claims["https://api.openai.com/auth"];
    let user = identity["chatgpt_user_id"]
        .as_str()
        .or_else(|| identity["user_id"].as_str())
        .ok_or(())?;
    let workspace = identity["chatgpt_account_id"].as_str().ok_or(())?;
    let claim_email = claims["https://api.openai.com/profile"]["email"]
        .as_str()
        .or_else(|| claims["email"].as_str());
    if email
        .zip(claim_email)
        .is_some_and(|(a, b)| !a.eq_ignore_ascii_case(b))
    {
        return Err(());
    }
    let key = format!(
        "codex/{workspace}/{user}/{}",
        email.unwrap_or_default().to_ascii_lowercase()
    );
    cached(&key, force, async {
        // The bearer is only attached to the fixed profile endpoint. Image requests are anonymous.
        let client = Client::builder()
            .user_agent(USER_AGENT)
            .https_only(true)
            .redirect(Policy::none())
            .timeout(Duration::from_secs(10))
            .build()
            .map_err(|_| ())?;
        let response = client
            .get(CHATGPT_PROFILE)
            .bearer_auth(token)
            .header("ChatGPT-Account-Id", workspace)
            .header(reqwest::header::ACCEPT, "application/json")
            .send()
            .await
            .map_err(|_| ())?;
        if !response.status().is_success() {
            return Err(());
        }
        let profile: Value = response.json().await.map_err(|_| ())?;
        if profile["id"].as_str() != Some(user)
            || email.is_some_and(|expected| {
                !profile["email"]
                    .as_str()
                    .or(claim_email)
                    .is_some_and(|actual| expected.eq_ignore_ascii_case(actual))
            })
        {
            return Err(());
        }
        match profile.get("picture") {
            Some(Value::Null) => Ok(None),
            Some(Value::String(value)) => download(&picture_url(value).ok_or(())?).await.map(Some),
            _ => Err(()),
        }
    })
    .await
}

fn picture_url(value: &str) -> Option<Url> {
    Url::parse(value).ok().filter(|url| {
        url.scheme() == "https"
            && url.has_host()
            && url.username().is_empty()
            && url.password().is_none()
    })
}

async fn download(url: &Url) -> Result<RgbaImage, ()> {
    let client = Client::builder()
        .user_agent(USER_AGENT)
        .https_only(true)
        .referer(false)
        .redirect(Policy::limited(3))
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(|_| ())?;
    let mut response = client
        .get(url.clone())
        .send()
        .await
        .map_err(|_| ())?
        .error_for_status()
        .map_err(|_| ())?;
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| ())? {
        if chunk.len() > MAX_BYTES - bytes.len() {
            return Err(());
        }
        bytes.extend_from_slice(&chunk);
    }
    decode(&bytes)
}

fn decode(bytes: &[u8]) -> Result<RgbaImage, ()> {
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|_| ())?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    Ok(reader
        .decode()
        .map_err(|_| ())?
        .resize_to_fill(96, 96, FilterType::Triangle)
        .into_rgba8())
}

async fn cached(
    key: &str,
    force: bool,
    fetch: impl Future<Output = Result<Option<RgbaImage>, ()>>,
) -> Result<Option<RgbaImage>, ()> {
    let Some(dir) = eframe::storage_dir("GMCanvas").map(|d| d.join("avatars")) else {
        return fetch.await;
    };
    let file = dir.join(format!("{:x}.png", Sha256::digest(key.as_bytes())));
    let saved = fs::metadata(&file)
        .ok()
        .filter(|m| m.len() <= MAX_BYTES as u64);
    let fresh = saved
        .as_ref()
        .and_then(|m| m.modified().ok())
        .and_then(|modified| modified.elapsed().ok())
        .is_some_and(|age| age < FRESH_FOR);
    let thumbnail = || {
        saved
            .as_ref()
            .and_then(|_| decode(&fs::read(&file).ok()?).ok())
    };
    if fresh && !force {
        if let Some(image) = thumbnail() {
            return Ok(Some(image));
        }
    }
    match fetch.await {
        Ok(Some(image)) => {
            if fs::create_dir_all(&dir).is_ok() {
                if let Ok(mut temp) = tempfile::NamedTempFile::new_in(dir) {
                    if image.write_to(temp.as_file_mut(), ImageFormat::Png).is_ok() {
                        let _ = temp.persist(&file);
                    }
                }
            }
            Ok(Some(image))
        }
        Ok(None) => {
            let _ = fs::remove_file(&file);
            Ok(None)
        }
        Err(()) => thumbnail().map(Some).ok_or(()),
    }
}
