use std::path::Path;
use std::sync::LazyLock;
use std::time::Duration;

use laravel::http::client;
use laravel::time::ToSpan;
use percent_encoding::percent_decode_str;
use regex::Regex;
use serde::Deserialize;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use url::Url;

static CUSTOMER_RESOURCE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^customers/(\d+)$").expect("valid customer resource regex"));
static ENV_KEY_LINE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^GOOGLE_ADS_[A-Z0-9_]+\s*=.*$").expect("valid env line regex"));

/// Outcome of exchanging an OAuth 2.0 authorization code for tokens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TokenExchangeResult {
    pub success: bool,
    pub refresh_token: Option<String>,
    pub access_token: Option<String>,
    pub error: Option<String>,
}

/// Interactive setup, OAuth2 token exchange, accessible customer discovery, and `.env` injection.
#[derive(Debug, Clone, Default)]
pub struct GoogleAdsSetup;

impl GoogleAdsSetup {
    pub const OAUTH_AUTH_ENDPOINT: &'static str = "https://accounts.google.com/o/oauth2/v2/auth";
    pub const OAUTH_TOKEN_ENDPOINT: &'static str = "https://oauth2.googleapis.com/token";
    pub const ACCESSIBLE_CUSTOMERS_ENDPOINT: &'static str =
        "https://googleads.googleapis.com/v23/customers:listAccessibleCustomers";
    pub const ADWORDS_SCOPE: &'static str = "https://www.googleapis.com/auth/adwords";
    pub const DATA_MANAGER_SCOPE: &'static str = "https://www.googleapis.com/auth/datamanager";
    pub const DEFAULT_SCOPES: &'static str =
        "https://www.googleapis.com/auth/adwords https://www.googleapis.com/auth/datamanager";
    pub const DEFAULT_REDIRECT_URI: &'static str = "http://127.0.0.1:8085";
    pub const ENV_SECTION_HEADER: &'static str = "# Google Ads Offline Conversions";

    /// Build the Google OAuth 2.0 authorization URL for offline Google Ads and Data Manager access.
    #[must_use]
    pub fn build_authorization_url(&self, client_id: &str, redirect_uri: Option<&str>) -> String {
        let redirect = redirect_uri
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(Self::DEFAULT_REDIRECT_URI);

        let mut url = Url::parse(Self::OAUTH_AUTH_ENDPOINT).expect("valid OAuth auth endpoint");
        url.query_pairs_mut()
            .append_pair("client_id", client_id.trim())
            .append_pair("redirect_uri", redirect)
            .append_pair("response_type", "code")
            .append_pair("scope", Self::DEFAULT_SCOPES)
            .append_pair("access_type", "offline")
            .append_pair("prompt", "consent");

        url.to_string()
    }

    /// Extract an authorization code from a raw code, percent-encoded code, query string, or redirect URL.
    #[must_use]
    pub fn extract_authorization_code(&self, input: &str) -> String {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return String::new();
        }

        if trimmed.contains("code=") {
            let query = if let Ok(url) = Url::parse(trimmed) {
                url.query().map(str::to_owned).unwrap_or_default()
            } else if let Some((_, q)) = trimmed.split_once('?') {
                q.to_owned()
            } else {
                trimmed.trim_start_matches('?').to_owned()
            };

            for (key, value) in url::form_urlencoded::parse(query.as_bytes()) {
                if key == "code" && !value.is_empty() {
                    return value.trim().to_owned();
                }
            }
        }

        percent_decode_str(trimmed).decode_utf8_lossy().into_owned()
    }

    /// Exchange an OAuth 2.0 authorization code for a refresh token and access token.
    pub async fn exchange_code_for_refresh_token(
        &self,
        client_id: &str,
        client_secret: &str,
        code_input: &str,
        redirect_uri: Option<&str>,
    ) -> TokenExchangeResult {
        let code = self.extract_authorization_code(code_input);
        if code.is_empty() {
            return TokenExchangeResult {
                success: false,
                refresh_token: None,
                access_token: None,
                error: Some("Authorization code is empty.".to_owned()),
            };
        }

        let redirect = redirect_uri
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(Self::DEFAULT_REDIRECT_URI);

        let response = match client::post(Self::OAUTH_TOKEN_ENDPOINT)
            .timeout(15.seconds())
            .form([
                ("code", code.as_str()),
                ("client_id", client_id.trim()),
                ("client_secret", client_secret.trim()),
                ("redirect_uri", redirect),
                ("grant_type", "authorization_code"),
            ])
            .await
        {
            Ok(res) => res,
            Err(err) => {
                return TokenExchangeResult {
                    success: false,
                    refresh_token: None,
                    access_token: None,
                    error: Some(err.to_string()),
                };
            }
        };

        let status = response.status();
        let payload = response
            .json::<serde_json::Value>()
            .unwrap_or_else(|_| serde_json::Value::Null);

        if !response.successful() {
            let error_desc = payload
                .get("error_description")
                .and_then(serde_json::Value::as_str)
                .or_else(|| payload.get("error").and_then(serde_json::Value::as_str))
                .map(str::to_owned)
                .unwrap_or_else(|| format!("HTTP {}", status.as_u16()));

            return TokenExchangeResult {
                success: false,
                refresh_token: None,
                access_token: None,
                error: Some(error_desc),
            };
        }

        let refresh_token = payload
            .get("refresh_token")
            .and_then(serde_json::Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let access_token = payload
            .get("access_token")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned);

        let Some(refresh_token) = refresh_token else {
            return TokenExchangeResult {
                success: false,
                refresh_token: None,
                access_token,
                error: Some(
                    "Google did not return a refresh_token. Ensure prompt=consent and access_type=offline were used."
                        .to_owned(),
                ),
            };
        };

        TokenExchangeResult {
            success: true,
            refresh_token: Some(refresh_token),
            access_token,
            error: None,
        }
    }

    /// Fetch accessible Google Ads customer IDs using an OAuth access token and developer token.
    pub async fn list_accessible_customers(
        &self,
        access_token: &str,
        developer_token: &str,
    ) -> Vec<String> {
        if access_token.trim().is_empty() || developer_token.trim().is_empty() {
            return Vec::new();
        }

        let Ok(response) = client::get(Self::ACCESSIBLE_CUSTOMERS_ENDPOINT)
            .token(access_token.trim())
            .header("developer-token", developer_token.trim())
            .timeout(10.seconds())
            .await
        else {
            return Vec::new();
        };

        if !response.successful() {
            return Vec::new();
        }

        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct AccessibleCustomersResponse {
            #[serde(default)]
            resource_names: Vec<String>,
        }

        let Ok(parsed) = response.json::<AccessibleCustomersResponse>() else {
            return Vec::new();
        };

        parsed
            .resource_names
            .into_iter()
            .filter_map(|name| {
                CUSTOMER_RESOURCE_RE
                    .captures(&name)
                    .and_then(|caps| caps.get(1).map(|m| m.as_str().to_owned()))
            })
            .collect()
    }

    /// Start a one-shot local HTTP listener on `redirect_uri` to capture the OAuth authorization code.
    pub async fn listen_for_authorization_code(
        &self,
        redirect_uri: Option<&str>,
        timeout: Duration,
    ) -> Option<String> {
        let redirect = redirect_uri.unwrap_or(Self::DEFAULT_REDIRECT_URI);
        let parsed = Url::parse(redirect).ok();
        let host = parsed
            .as_ref()
            .and_then(Url::host_str)
            .unwrap_or("127.0.0.1");
        let port = parsed.as_ref().and_then(Url::port).unwrap_or(8085);

        let listener = TcpListener::bind(format!("{host}:{port}")).await.ok()?;
        self.accept_code_from_listener(&listener, timeout).await
    }

    /// Capture the OAuth code from an already-bound [`TcpListener`] (useful for tests on port 0).
    pub async fn accept_code_from_listener(
        &self,
        listener: &TcpListener,
        timeout: Duration,
    ) -> Option<String> {
        let (mut stream, _) = tokio::time::timeout(timeout, listener.accept())
            .await
            .ok()?
            .ok()?;

        let (reader, mut writer) = stream.split();
        let mut buf_reader = BufReader::new(reader);
        let mut request_line = String::new();
        let _ = buf_reader.read_line(&mut request_line).await.ok()?;

        let code = request_line
            .split_whitespace()
            .nth(1)
            .map(|target| self.extract_authorization_code(target))
            .unwrap_or_default();

        let body = if !code.is_empty() {
            "<html><body style=\"font-family:sans-serif;text-align:center;padding:3rem;\">\
             <h2 style=\"color:#16a34a;\">&#10003; Google Ads Authentication Complete</h2>\
             <p>You can close this browser tab and return to your terminal.</p>\
             </body></html>"
        } else {
            "<html><body style=\"font-family:sans-serif;text-align:center;padding:3rem;\">\
             <h2 style=\"color:#dc2626;\">Authentication Code Missing</h2>\
             <p>Please return to your terminal and paste the authorization code manually.</p>\
             </body></html>"
        };

        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=UTF-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );

        let _ = writer.write_all(response.as_bytes()).await;
        let _ = writer.flush().await;

        (!code.is_empty()).then_some(code)
    }

    /// Inject or update Google Ads environment variables in a dedicated section of `.env`.
    pub fn write_env_section(
        &self,
        variables: &[(&str, Option<&str>)],
        env_path: Option<&Path>,
    ) -> std::io::Result<()> {
        let path = env_path.unwrap_or_else(|| Path::new(".env"));
        let mut content = if path.is_file() {
            std::fs::read_to_string(path)?
        } else {
            String::new()
        };

        let mut remaining: Vec<String> = Vec::new();

        for &(key, value) in variables {
            let formatted = format_env_line(key, value.unwrap_or(""));
            let pattern = format!(r"(?m)^(?:#\s*)?{}\s*=.*$", regex::escape(key));
            let re = Regex::new(&pattern).expect("valid env replacement regex");

            if re.is_match(&content) {
                content = re
                    .replace(&content, regex::NoExpand(&formatted))
                    .into_owned();
            } else {
                remaining.push(formatted);
            }
        }

        if !remaining.is_empty() {
            let new_lines = remaining.join("\n");

            if let Some(last_match) = ENV_KEY_LINE_RE.find_iter(&content).last() {
                let insert_pos = last_match.end();
                content = format!(
                    "{}\n{}{}",
                    &content[..insert_pos],
                    new_lines,
                    &content[insert_pos..]
                );
            } else {
                let trimmed = content.trim_end();
                content = if trimmed.is_empty() {
                    format!("{}\n{new_lines}\n", Self::ENV_SECTION_HEADER)
                } else {
                    format!("{trimmed}\n\n{}\n{new_lines}\n", Self::ENV_SECTION_HEADER)
                };
            }
        }

        if !content.is_empty() && !content.ends_with('\n') {
            content.push('\n');
        }

        std::fs::write(path, content)
    }
}

fn format_env_line(key: &str, value: &str) -> String {
    let escaped = value.replace('\\', "\\\\").replace('"', "\\\"");
    format!("{key}=\"{escaped}\"")
}
