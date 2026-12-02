# Laravel Google Ads Offline Conversions (Rust)

[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg?style=flat-square)](LICENSE.md)

Production-ready, drop-in offline conversion tracking for **Laravel for Rust** (`laravel-rust`). Captures Google Ads click identifiers (`gclid`, `gbraid`, `wbraid`), buffers conversions in cache with zero database lag, and uploads them to the **Google Data Manager API** (`events:ingest`) or legacy **Google Ads API v23** (`uploadClickConversions`).

> ### ⚡ Need Meta CAPI, TikTok, LinkedIn, Microsoft Ads, or WooCommerce?
> If you need multi-channel server-to-server tracking across **Meta CAPI**, **TikTok Events API**, **LinkedIn CAPI**, **Microsoft Advertising**, an **in-app live reporting dashboard**, or turnkey **WordPress & WooCommerce** integration, check out [OmniSignal Pro](https://omnisignal.dev).

---

## Key Features

- **Full Click Attribution**: Captures `gclid` (Search/Display) as well as `gbraid` and `wbraid` (iOS 14.5+ ATT app/web clicks) and maintains attribution across visitor sessions, cookies, and database history.
- **One-Line Recording**: Record conversions from anywhere — HTTP handlers, queued jobs, event listeners (`tracker.record(RecordConversion::new("Purchase").value(99.0))`).
- **GDPR, ePrivacy & Consent Mode v2 Ready**: Prior-consent cookie gating (`Always`, `Never`, `Auto`, or custom closure resolver), `forget_visitor()` right-to-erasure across cache + DB, retention pruning (`LeadStore::prune_expired`), and explicit Google Consent Mode signals (`ad_user_data`, `ad_personalization`).
- **Enhanced Conversions for Leads**: Strict data minimization with SHA-256 hashed normalized email (including Gmail dot/`+tag` normalization) and E.164 phone numbers, plus `visitor:<id>` fallback when no click ID is present.
- **First-Class Testing Support**: Built-in `GoogleAdsConversions::fake()` (`app.swap(GoogleAdsConversions::fake())`) with fluent assertion helpers, plus native `laravel::http::client::fake()` compatibility.
- **High Performance & Safe Batching**: Buffers in cache behind a 16-shard, lock-guarded dirty set (`crc32fast`), syncs to database, and uploads in batched requests of up to 2,000 conversions.
- **Pluggable Persistence**: Ships with a default `leads` migration and `DatabaseLeadStore` supporting SQLite, PostgreSQL, and MySQL/MariaDB, or swap in a custom `Arc<dyn LeadStore>` / table name.
- **CLI Tooling**: Full `laravel` console command suite (`google-ads:install`, `google-ads:test-connection`, `ad-conversions:sync`, `ad-conversions:upload`, `ad-conversions:diagnose`, `ad-conversions:requeue`).

Requires **Rust 1.99+** (Edition 2024) and **Laravel for Rust `0.1`**.

---

## Installation

Add the crate to your Laravel for Rust application:

```bash
cargo add laravel-google-ads-conversions
```

Or enable MiniJinja template helper functions (`google_ads_script()`, `google_ads_click_inputs()`, `google_ads_gclid()`, `google_ads_navigation_tracking()`):

```bash
cargo add laravel-google-ads-conversions --features minijinja
```

Register the service provider, exempt the attribution cookies from encryption, and attach the `CaptureGclid` middleware in `src/app.rs`:

```rust
use laravel::Application;
use laravel::cookie::EncryptCookies;
use laravel::foundation::ApplicationBuilder;
use laravel_google_ads_conversions::{
    CaptureGclid, GoogleAdsConversions, GoogleAdsConversionsServiceProvider,
    UploadPendingConversions,
};

pub fn configure() -> ApplicationBuilder {
    Application::configure()
        .with_providers(|providers| {
            providers.add(GoogleAdsConversionsServiceProvider);
        })
        .with_middleware(|middleware, _| {
            // Allow client-side scripts to read attribution cookies
            middleware.replace(EncryptCookies::except(
                GoogleAdsConversions::default_cookie_names(),
            ));

            middleware.web(|web| {
                web.append(CaptureGclid);
            });
        })
        .with_schedule(|schedule, _| {
            schedule.job(UploadPendingConversions).hourly();
            schedule.command("ad-conversions:prune").daily();
        })
}
```

Run the interactive OAuth & `.env` setup wizard and database migrations:

```bash
laravel google-ads:install --setup --listen
laravel migrate
```

---

## Configuration

Add the following variables to your `.env` file (or let `laravel google-ads:install --setup` write them for you):

```ini
# Google Ads Offline Conversions
GOOGLE_ADS_DEVELOPER_TOKEN="your-developer-token"
GOOGLE_ADS_CLIENT_ID="your-client-id.apps.googleusercontent.com"
GOOGLE_ADS_CLIENT_SECRET="your-client-secret"
GOOGLE_ADS_REFRESH_TOKEN="your-refresh-token"
GOOGLE_ADS_CUSTOMER_ID="1234567890"
GOOGLE_ADS_LOGIN_CUSTOMER_ID=""
GOOGLE_ADS_UPLOAD_API="data_manager" # "data_manager" (default) or "google_ads"
```

You can also customize any option in Rust inside `.with_config(|config, _| { ... })` on `GoogleAdsConversionsConfig`:

```rust
use laravel_google_ads_conversions::{EventConfig, GoogleAdsConversionsConfig};

Application::configure().with_config(|config, _| {
    let ads = config.section_mut::<GoogleAdsConversionsConfig>();
    ads.events.insert(
        "Purchase".to_owned(),
        EventConfig::Detailed {
            action: "customers/1234567890/conversionActions/111222333".to_owned(),
            value: Some(99.0),
            currency: Some("USD".to_owned()),
        },
    );
    ads.enhanced_conversions.enabled = true;
});
```

---

## Usage

### 1. Record a Conversion Event (Server-Side)

```rust
use laravel::container::Inject;
use laravel::prelude::*;
use laravel_google_ads_conversions::{
    GoogleAdsConversions, RecordConversion, UserDataInput,
};

pub async fn store(
    tracker: Inject<GoogleAdsConversions>,
    request: Request,
) -> laravel::Result<Redirect> {
    let conversion = RecordConversion::new("Purchase")
        .value(99.0)
        .currency("USD")
        .order_id("ORD-9821")
        .user_identifiers(UserDataInput {
            email: Some("customer@example.com".to_owned()),
            phone: Some("+15551234567".to_owned()),
            phone_number: None,
        })
        .with_request(&request, &tracker)
        .await;

    tracker.record(conversion).await?;

    Ok(Redirect::to("/thank-you"))
}
```

### 2. Client-Side Tracking & MiniJinja Helpers

With the `minijinja` feature enabled, call the registered helpers inside your templates (or use `laravel_google_ads_conversions::views::*` directly in Inertia/HTML):

```html
<!-- Inject window.trackGoogleAdsConversion(eventName, value, currency, orderId) -->
{{ google_ads_script() }}

<!-- Inject forward page-navigation & SPA micro-conversion tracking -->
{{ google_ads_navigation_tracking() }}

<!-- Inject hidden gclid/gbraid/wbraid inputs inside forms -->
<form action="/contact" method="POST">
    {{ csrf_field() }}
    {{ google_ads_click_inputs() }}
    <input type="text" name="name" required>
    <button type="submit">Submit</button>
</form>
```

And from frontend JavaScript:

```javascript
window.trackGoogleAdsConversion('Add to Cart', 49.99, 'USD');
```

### 3. Built-In Tracking Endpoint

`GoogleAdsConversionsServiceProvider` automatically registers `POST /api/google-ads/track-conversion` (configurable via `GoogleAdsConversionsConfig::routes`), accepting JSON/form payloads (`event`, optional `value`, `currency`, `gclid`, `gbraid`, `wbraid`, `order_id`) and returning `{ "success": true | false }`.

### 4. Console Commands

```bash
laravel google-ads:install --setup --listen
laravel google-ads:test-connection
laravel ad-conversions:sync
laravel ad-conversions:upload --dry-run --force
laravel ad-conversions:diagnose --days=30
laravel ad-conversions:requeue --status=uploaded --since="2026-06-15" --upload
laravel ad-conversions:prune
```

### 5. Testing with `GoogleAdsConversions::fake()`

```rust
use laravel::testing::prelude::*;
use laravel_google_ads_conversions::GoogleAdsConversions;

#[laravel::test]
async fn booking_records_conversion(app: Application) {
    let ads = app.swap(GoogleAdsConversions::fake());

    app.post("/book").await.assert_ok();

    ads.assert_recorded("Demo Booked", Some(250.0));
    ads.assert_not_recorded("Other Event");
}
```

---

## License

The MIT License (MIT). Please see [LICENSE.md](LICENSE.md) for more information.
