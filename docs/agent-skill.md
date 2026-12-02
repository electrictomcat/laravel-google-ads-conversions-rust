# Agent Skill: `laravel-google-ads-conversions` (Laravel for Rust)

Use this skill when integrating or maintaining `laravel-google-ads-conversions` in a **Laravel for Rust** (`laravel-rust`) application.

## Setup Checklist

1. Add the crate in `Cargo.toml` (with `features = ["minijinja"]` if using MiniJinja `.html` templates).
2. Register `GoogleAdsConversionsServiceProvider` in `src/app.rs` via `.with_providers(|p| { p.add(GoogleAdsConversionsServiceProvider); })`.
3. Exclude attribution cookies from encryption in `.with_middleware`:
   - `middleware.replace(EncryptCookies::except(GoogleAdsConversions::default_cookie_names()));`
   - Append `CaptureGclid` to `middleware.web(...)`.
4. Schedule `UploadPendingConversions` hourly and `ad-conversions:prune` daily in `.with_schedule`.
5. Run `laravel migrate` to create the `leads` table.

## Key Rules

- **Typed Click Identifiers**: Always store `ClickIdentifier` (`gclid`, `gbraid`, or `wbraid`) instead of bare strings when persisting outside `leads`, because Google rejects `gbraid`/`wbraid` values sent in the `gclid` field.
- **No User Identifiers with Braids**: Never send Enhanced Conversions `userIdentifiers` alongside `gbraid` or `wbraid` — `ConversionUploader` strips them automatically to avoid Google's `VALUE_MUST_BE_UNSET` rejection.
- **Testing**:
  - Use `app.swap(GoogleAdsConversions::fake())` to assert recorded conversions without touching cache or DB.
  - Use `laravel::http::client::fake()` to test `ConversionUploader`, `GoogleAdsSetup`, `probe_account()`, and `upload_diagnostics()` without network calls.
  - Use `app.travel(...)` (`laravel::now()`) rather than `std::time::SystemTime` when testing 6-hour upload delays, retry backoffs, or 90-day retention expiration.
