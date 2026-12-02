use std::path::PathBuf;
use std::time::Duration;

use laravel::config::Section;
use laravel::console::{Console, command};
use laravel::container::Inject;

use crate::config::GoogleAdsConversionsConfig;
use crate::support::GoogleAdsSetup;

/// Configure Google Ads credentials, authenticate with Google OAuth, and inject `.env` settings.
#[command("google-ads:install", visible_alias = "ad-conversions:install")]
pub async fn install_command(
    /// Force interactive Google Ads credential and OAuth setup.
    #[arg(long)]
    setup: bool,
    /// Start a temporary local HTTP listener on the redirect URI to capture the OAuth code.
    #[arg(long)]
    listen: bool,
    /// OAuth 2.0 redirect URI used to generate the authentication link.
    #[arg(long, default_value = GoogleAdsSetup::DEFAULT_REDIRECT_URI)]
    redirect_uri: String,
    /// Optional custom path to the `.env` file.
    #[arg(long)]
    env_path: Option<PathBuf>,
    console: &mut Console,
    config: Section<GoogleAdsConversionsConfig>,
    setup_helper: Inject<GoogleAdsSetup>,
) -> laravel::Result<()> {
    console.info("Installing Google Ads Offline Conversions package");
    console.line("  Note: In Laravel for Rust, config lives in GoogleAdsConversionsConfig and migrations are registered by GoogleAdsConversionsServiceProvider.");
    console.new_line();

    console.info("Checking Google Ads credentials in environment:");
    let mut missing = check_missing_credentials(&config, console, true);

    let should_run_setup = if setup {
        true
    } else if !missing.is_empty() && console.is_interactive() {
        console.new_line();
        console
            .confirm("Would you like to configure your Google Ads credentials interactively now?")
            .default(true)
            .await?
    } else {
        false
    };

    if should_run_setup {
        run_interactive_setup(
            console,
            &config,
            &setup_helper,
            listen,
            &redirect_uri,
            env_path.as_deref(),
        )
        .await?;
        missing.clear();
    }

    console.new_line();
    if missing.is_empty() {
        console.info(
            "Google Ads is ready! Run `laravel google-ads:test-connection` to test API connectivity.",
        );
    } else {
        console
            .warn("Add the missing credentials to your .env file to begin uploading conversions.");
    }

    console.new_line();
    console.line("─────────────────────────────────────────────────────────────────");
    console.line("Need Meta CAPI, TikTok, LinkedIn, Microsoft Ads, and Live Analytics?");
    console.line("Upgrade to OmniSignal Pro at https://omnisignal.dev");
    console.line("─────────────────────────────────────────────────────────────────");

    Ok(())
}

fn check_missing_credentials(
    config: &GoogleAdsConversionsConfig,
    console: &mut Console,
    output_lines: bool,
) -> Vec<&'static str> {
    let checks: [(&str, Option<&str>); 5] = [
        (
            "GOOGLE_ADS_DEVELOPER_TOKEN",
            config.developer_token.as_deref(),
        ),
        ("GOOGLE_ADS_CLIENT_ID", config.client_id.as_deref()),
        ("GOOGLE_ADS_CLIENT_SECRET", config.client_secret.as_deref()),
        ("GOOGLE_ADS_REFRESH_TOKEN", config.refresh_token.as_deref()),
        (
            "GOOGLE_ADS_CUSTOMER_ID",
            (!config.customer_id.is_empty()).then_some(config.customer_id.as_str()),
        ),
    ];

    let mut missing = Vec::new();
    for (env_var, val) in checks {
        if val.is_none_or(str::is_empty) {
            missing.push(env_var);
            if output_lines {
                console.error(format!("{env_var} is missing"));
            }
        } else if output_lines {
            console.success(format!("{env_var} configured"));
        }
    }
    missing
}

async fn run_interactive_setup(
    console: &mut Console,
    config: &GoogleAdsConversionsConfig,
    setup: &GoogleAdsSetup,
    listen: bool,
    redirect_uri: &str,
    env_path: Option<&std::path::Path>,
) -> laravel::Result<()> {
    console.new_line();
    console.info("─── Step 1/4: Google Cloud OAuth 2.0 Credentials ───");
    console.line("  Create or view your OAuth 2.0 Client ID (Desktop or Web application) at:");
    console.line("  https://console.cloud.google.com/apis/credentials");
    console.line("  Ensure both the Google Ads API and Google Data Manager API are enabled:");
    console.line("  https://console.cloud.google.com/apis/library/googleads.googleapis.com");
    console.line("  https://console.cloud.google.com/apis/library/datamanager.googleapis.com");

    let client_id = console
        .ask("Enter your Google OAuth Client ID (GOOGLE_ADS_CLIENT_ID)")
        .default(config.client_id.clone().unwrap_or_default())
        .await?
        .trim()
        .to_owned();

    let client_secret = console
        .ask("Enter your Google OAuth Client Secret (GOOGLE_ADS_CLIENT_SECRET)")
        .default(config.client_secret.clone().unwrap_or_default())
        .await?
        .trim()
        .to_owned();

    console.new_line();
    console.info("─── Step 2/4: Google OAuth Authentication (Refresh Token) ───");

    let mut refresh_token = config.refresh_token.clone().unwrap_or_default();
    let mut access_token: Option<String> = None;

    let effective_redirect = if redirect_uri.trim().is_empty() {
        GoogleAdsSetup::DEFAULT_REDIRECT_URI
    } else {
        redirect_uri.trim()
    };

    if !client_id.is_empty() && !client_secret.is_empty() {
        let auth_url = setup.build_authorization_url(&client_id, Some(effective_redirect));
        console.line("  Open this link in your browser to authorize access to Google Ads:");
        console.new_line();
        console.line(format!("  {auth_url}"));
        console.new_line();
        console.line(format!(
            "  (If using a Web Application OAuth client, ensure {effective_redirect} is in Authorized redirect URIs)"
        ));

        let mut code_input = String::new();
        if listen {
            console.info(format!(
                "Listening for OAuth callback on {effective_redirect}..."
            ));
            if let Some(captured) = setup
                .listen_for_authorization_code(Some(effective_redirect), Duration::from_secs(120))
                .await
            {
                code_input = captured;
                console.success("Captured authorization code from browser callback");
            } else {
                console.warn(
                    "Could not capture callback automatically. You can paste the code or redirect URL below.",
                );
            }
        }

        if code_input.is_empty() {
            code_input = console
                .ask("Paste the authorization code (or full redirect URL from your browser), or press Enter to input a Refresh Token directly")
                .default("")
                .await?
                .trim()
                .to_owned();
        }

        if !code_input.is_empty() {
            let result = setup
                .exchange_code_for_refresh_token(
                    &client_id,
                    &client_secret,
                    &code_input,
                    Some(effective_redirect),
                )
                .await;

            if result.success
                && let Some(rt) = result.refresh_token
            {
                refresh_token = rt;
                access_token = result.access_token;
                console.success("Successfully exchanged authorization code for Refresh Token!");
            } else {
                console.error(format!(
                    "Could not exchange authorization code: {}",
                    result.error.as_deref().unwrap_or("Unknown error")
                ));
                refresh_token = console
                    .ask(
                        "Enter your Google OAuth Refresh Token manually (GOOGLE_ADS_REFRESH_TOKEN)",
                    )
                    .default(refresh_token)
                    .await?
                    .trim()
                    .to_owned();
            }
        } else {
            refresh_token = console
                .ask("Enter your Google OAuth Refresh Token (GOOGLE_ADS_REFRESH_TOKEN)")
                .default(refresh_token)
                .await?
                .trim()
                .to_owned();
        }
    } else {
        refresh_token = console
            .ask("Enter your Google OAuth Refresh Token (GOOGLE_ADS_REFRESH_TOKEN)")
            .default(refresh_token)
            .await?
            .trim()
            .to_owned();
    }

    console.new_line();
    console.info("─── Step 3/4: Google Ads Developer Token ───");
    console.line("  Retrieve your Developer Token from your Google Ads Manager (MCC) account under Admin -> API Center:");
    console.line("  https://ads.google.com/aw/apicenter");

    let developer_token = console
        .ask("Enter your Google Ads Developer Token (GOOGLE_ADS_DEVELOPER_TOKEN)")
        .default(config.developer_token.clone().unwrap_or_default())
        .await?
        .trim()
        .to_owned();

    console.new_line();
    console.info("─── Step 4/4: Google Ads Account IDs ───");

    let mut default_customer_id = config.customer_id.clone();
    if let Some(ref at) = access_token
        && !at.is_empty()
        && !developer_token.is_empty()
    {
        let accessible = setup.list_accessible_customers(at, &developer_token).await;
        if !accessible.is_empty() {
            console.success(format!(
                "Discovered accessible Google Ads Customer ID(s): {}",
                accessible.join(", ")
            ));
            if default_customer_id.is_empty() {
                default_customer_id = accessible[0].clone();
            }
        }
    }

    let customer_id = console
        .ask("Enter your 10-digit Google Ads Customer ID (GOOGLE_ADS_CUSTOMER_ID)")
        .default(default_customer_id)
        .await?
        .trim()
        .replace('-', "");

    let login_customer_id = console
        .ask("Enter your Manager (MCC) Login Customer ID if applicable (GOOGLE_ADS_LOGIN_CUSTOMER_ID, leave blank if none)")
        .default(config.login_customer_id.clone().unwrap_or_default())
        .await?
        .trim()
        .replace('-', "");

    let write_res = setup.write_env_section(
        &[
            ("GOOGLE_ADS_DEVELOPER_TOKEN", Some(&developer_token)),
            ("GOOGLE_ADS_CLIENT_ID", Some(&client_id)),
            ("GOOGLE_ADS_CLIENT_SECRET", Some(&client_secret)),
            ("GOOGLE_ADS_REFRESH_TOKEN", Some(&refresh_token)),
            ("GOOGLE_ADS_CUSTOMER_ID", Some(&customer_id)),
            ("GOOGLE_ADS_LOGIN_CUSTOMER_ID", Some(&login_customer_id)),
        ],
        env_path,
    );

    console.new_line();
    match write_res {
        Ok(()) => console.info("Injected Google Ads credentials section into .env successfully."),
        Err(err) => {
            console.error(format!(
                "Failed to write Google Ads credentials to .env file: {err}"
            ));
        }
    }

    Ok(())
}
