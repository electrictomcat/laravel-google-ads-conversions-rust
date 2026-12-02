mod common;

use std::collections::HashMap;
use std::time::Duration;

use laravel::http::client;
use laravel::testing::prelude::*;
use laravel_google_ads_conversions::{
    ClickIdentifier, ClickIdentifierKind, ConsentInput, ConsentManager, ConsentStatus, EventConfig,
    EventResolver, GoogleAdsConversionsConfig, GoogleAdsSetup, UnknownConsentFallback,
    UserDataHasher, UserDataInput,
};
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

#[test]
fn click_identifier_tracks_kind_and_round_trips() {
    let gclid = ClickIdentifier::gclid("EAIaIQobChMI-abc");
    assert!(gclid.is_gclid());
    assert_eq!(gclid.to_string(), "gclid:EAIaIQobChMI-abc");
    assert_eq!(
        gclid.to_arguments(),
        (Some("EAIaIQobChMI-abc".to_owned()), None, None)
    );

    let gbraid = ClickIdentifier::gbraid("0AAAAAgbraid123");
    assert!(!gbraid.is_gclid());
    assert_eq!(gbraid.kind, ClickIdentifierKind::Gbraid);
    assert_eq!(
        gbraid.to_arguments(),
        (None, Some("0AAAAAgbraid123".to_owned()), None)
    );

    let wbraid = ClickIdentifier::from_stored("wbraid:0AAAAAwbraid456").expect("valid stored");
    assert_eq!(wbraid.kind, ClickIdentifierKind::Wbraid);
    assert!(ClickIdentifier::looks_like_braid(&wbraid.value));
    assert!(!ClickIdentifier::looks_like_braid(&gclid.value));
    assert_eq!(ClickIdentifier::from_stored("invalid"), None);
    assert_eq!(ClickIdentifier::from_stored("gclid:"), None);
}

#[test]
fn event_resolver_supports_exact_prefix_and_unmapped_modes() {
    let mut events = HashMap::new();
    events.insert(
        "Contact Form".to_owned(),
        EventConfig::Action("Lead Form Submitted".to_owned()),
    );
    events.insert(
        "Demo Booked".to_owned(),
        EventConfig::Detailed {
            action: "Demo Action".to_owned(),
            value: Some(250.0),
            currency: Some("eur".to_owned()),
        },
    );
    events.insert(
        "Page Navigation".to_owned(),
        EventConfig::Detailed {
            action: "Page Nav Action".to_owned(),
            value: Some(1.0),
            currency: Some("USD".to_owned()),
        },
    );

    let cfg = GoogleAdsConversionsConfig {
        events,
        default_currency: "usd".to_owned(),
        allow_unmapped_events: true,
        ..Default::default()
    };

    let resolver = EventResolver::from_config(&cfg);
    assert_eq!(
        resolver.action("Contact Form").as_deref(),
        Some("Lead Form Submitted")
    );
    assert_eq!(
        resolver.action("Page Navigation: /pricing").as_deref(),
        Some("Page Nav Action")
    );
    assert_eq!(resolver.value("Demo Booked", None), Some(250.0));
    assert_eq!(resolver.value("Demo Booked", Some(400.0)), Some(400.0));
    assert_eq!(resolver.currency("Demo Booked", None), "EUR");
    assert_eq!(resolver.currency("Demo Booked", Some("gbp")), "GBP");
    assert_eq!(resolver.currency("Unmapped", None), "USD");
    assert_eq!(resolver.action("Unmapped").as_deref(), Some("Unmapped"));

    let strict_cfg = GoogleAdsConversionsConfig {
        allow_unmapped_events: false,
        ..cfg
    };
    let strict_resolver = EventResolver::from_config(&strict_cfg);
    assert_eq!(strict_resolver.action("Unmapped"), None);
}

#[test]
fn user_data_hasher_normalizes_emails_and_e164_phones() {
    let hasher = UserDataHasher::new(Some("1".to_owned()));

    assert_eq!(
        hasher
            .normalize_email("  Test.User+tag@Example.COM ")
            .as_deref(),
        Some("test.user+tag@example.com")
    );
    assert_eq!(
        hasher.hash_email("t.e.s.t+promo@gmail.com"),
        hasher.hash_email("test@gmail.com")
    );
    assert_eq!(
        hasher.hash_email("a.b+x@googlemail.com"),
        hasher.hash_email("ab@googlemail.com")
    );
    assert_ne!(
        hasher.hash_email("test.user@example.com"),
        hasher.hash_email("testuser@example.com")
    );

    assert_eq!(
        hasher.normalize_phone("+44 20 7946 0958").as_deref(),
        Some("+442079460958")
    );
    assert_eq!(
        hasher.normalize_phone("(555) 123-4567").as_deref(),
        Some("+15551234567")
    );
    assert_eq!(
        hasher.normalize_phone("15551234567").as_deref(),
        Some("+15551234567")
    );

    let uk_hasher = UserDataHasher::new(Some("44".to_owned()));
    assert_eq!(
        uk_hasher.normalize_phone("020 7946 0958").as_deref(),
        Some("+442079460958")
    );

    let no_code_hasher = UserDataHasher::new(None);
    assert_eq!(no_code_hasher.hash_phone("(555) 123-4567"), None);
    assert_eq!(no_code_hasher.hash_phone("12345"), None);
    assert_eq!(no_code_hasher.hash_phone("not a phone"), None);

    let hashed = hasher.hash_user_identifiers(&UserDataInput {
        email: Some("User@Example.com".to_owned()),
        phone: Some("+14155552671".to_owned()),
        phone_number: None,
    });
    assert_eq!(hashed.len(), 2);
}

#[test]
fn consent_manager_resolves_statuses_and_fails_closed_on_unknown() {
    let manager = ConsentManager::default();
    assert_eq!(manager.map_str_to_status("GRANTED"), ConsentStatus::Granted);
    assert_eq!(
        manager.map_str_to_status("accepted"),
        ConsentStatus::Granted
    );
    assert_eq!(manager.map_str_to_status("DENIED"), ConsentStatus::Denied);
    assert_eq!(manager.map_str_to_status("bogus"), ConsentStatus::Denied);

    let permissive_cfg = GoogleAdsConversionsConfig {
        consent: laravel_google_ads_conversions::ConsentConfig {
            unknown_maps_to: UnknownConsentFallback::Unspecified,
            ..Default::default()
        },
        ..Default::default()
    };
    let permissive = ConsentManager::from_config(&permissive_cfg);
    assert_eq!(
        permissive.map_str_to_status("bogus"),
        ConsentStatus::Unspecified
    );

    let signal = manager
        .resolve_consent(Some(&ConsentInput::detailed(Some("GRANTED"), Some(false))))
        .expect("consent resolved");
    assert_eq!(signal.ad_user_data, Some(ConsentStatus::Granted));
    assert_eq!(signal.ad_personalization, Some(ConsentStatus::Denied));
}

#[test]
fn google_ads_setup_builds_auth_url_extracts_code_and_writes_env() {
    let setup = GoogleAdsSetup;
    let url = setup.build_authorization_url("client-123", None);
    let decoded = percent_encoding::percent_decode_str(&url)
        .decode_utf8_lossy()
        .into_owned();
    assert!(decoded.contains(GoogleAdsSetup::ADWORDS_SCOPE));
    assert!(decoded.contains(GoogleAdsSetup::DATA_MANAGER_SCOPE));
    assert!(decoded.contains("access_type=offline"));
    assert!(decoded.contains("prompt=consent"));

    assert_eq!(
        setup.extract_authorization_code("http://127.0.0.1:8085/?code=4%2Fabc123&scope=test"),
        "4/abc123"
    );
    assert_eq!(
        setup.extract_authorization_code("4%2Fraw_code"),
        "4/raw_code"
    );

    let dir = std::env::temp_dir().join(format!("ads-setup-test-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let env_file = dir.join(".env");
    std::fs::write(
        &env_file,
        "APP_NAME=Laravel\n# GOOGLE_ADS_CUSTOMER_ID=old\n",
    )
    .unwrap();

    setup
        .write_env_section(
            &[
                ("GOOGLE_ADS_CUSTOMER_ID", Some("1234567890")),
                ("GOOGLE_ADS_DEVELOPER_TOKEN", Some("dev-tok")),
            ],
            Some(&env_file),
        )
        .unwrap();

    let written = std::fs::read_to_string(&env_file).unwrap();
    assert!(written.contains("APP_NAME=Laravel"));
    assert!(written.contains("GOOGLE_ADS_CUSTOMER_ID=\"1234567890\""));
    assert!(written.contains("GOOGLE_ADS_DEVELOPER_TOKEN=\"dev-tok\""));

    let _ = std::fs::remove_dir_all(&dir);
}

#[laravel::test(app = common::create)]
async fn google_ads_setup_exchanges_code_and_lists_accessible_customers(_app: Application) {
    let _http = client::fake()
        .with(
            GoogleAdsSetup::OAUTH_TOKEN_ENDPOINT,
            json!({
                "access_token": "ya29.access",
                "refresh_token": "1//refresh"
            }),
        )
        .with(
            GoogleAdsSetup::ACCESSIBLE_CUSTOMERS_ENDPOINT,
            json!({
                "resourceNames": [
                    "customers/1112223334",
                    "customers/5556667778"
                ]
            }),
        );

    let setup = GoogleAdsSetup;
    let res = setup
        .exchange_code_for_refresh_token("cid", "csec", "http://127.0.0.1:8085/?code=mycode", None)
        .await;
    assert!(res.success);
    assert_eq!(res.refresh_token.as_deref(), Some("1//refresh"));
    assert_eq!(res.access_token.as_deref(), Some("ya29.access"));

    let customers = setup
        .list_accessible_customers("ya29.access", "dev-tok")
        .await;
    assert_eq!(customers, vec!["1112223334", "5556667778"]);
}

#[tokio::test]
async fn google_ads_setup_loopback_listener_captures_code() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let setup = GoogleAdsSetup;

    let server_fut = setup.accept_code_from_listener(&listener, Duration::from_secs(5));
    let client_fut = async move {
        let mut stream = TcpStream::connect(addr).await.unwrap();
        stream
            .write_all(b"GET /?code=captured_oauth_code HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n")
            .await
            .unwrap();
        let mut buf = Vec::new();
        let _ = stream.read_to_end(&mut buf).await;
        String::from_utf8_lossy(&buf).into_owned()
    };

    let (code, html_response) = tokio::join!(server_fut, client_fut);
    assert_eq!(code.as_deref(), Some("captured_oauth_code"));
    assert!(html_response.contains("Google Ads Authentication Complete"));
}
