# Changelog

All notable changes to `laravel-google-ads-conversions` (Laravel for Rust) will be documented in this file.

## 0.1.0 - 2026-12-02

### Added
- Initial Laravel for Rust port with feature parity to `electrictomcat/laravel-google-ads-conversions`:
  - `GoogleAdsConversionsServiceProvider`, `GoogleAdsConversionsConfig` (with `from_env` support), and `leads` database migration.
  - `CaptureGclid` middleware for `gclid`, `gbraid`, `wbraid`, visitor UUIDs, UTM/Google query parameters, GDPR/ePrivacy cookie consent gating (`Always`, `Never`, `Auto`, and custom closure resolver), and automatic MiniJinja view sharing.
  - `POST /api/google-ads/track-conversion` validated endpoint (`track_conversion`).
  - `GoogleAdsConversions` service with 16-shard CRC32 dirty buckets, atomic cache locks, legacy unsharded dirty-set draining, `visitor:<id>` Enhanced Conversions fallback, deduplicating `sync_to_database()`, and `forget_visitor()` GDPR erasure.
  - `ConversionUploader` supporting **Google Data Manager API** (`events:ingest` with fast-fail per-event isolation retry) and **legacy Google Ads API v23 REST** (`uploadClickConversions`, `googleAds:search`), 90-day click rejection, retry backoff, `max_retries` permanent rejection, `validate_only` dry-run mode, Slack/Discord/generic webhooks, and `ConversionAlertMail`.
  - `UserDataHasher` (Gmail/Googlemail dot & `+tag` normalization, E.164 phone normalization, SHA-256 hashing) and `ConsentManager` (Consent Mode v2 fail-closed mapping).
  - `UploadPendingConversions` queueable job with cache-lock uniqueness guard.
  - Console commands: `google-ads:install`, `google-ads:test-connection`, `ad-conversions:sync`, `ad-conversions:upload`, `ad-conversions:diagnose`, `ad-conversions:requeue`, and `ad-conversions:prune`.
  - HTML & optional `minijinja` template helpers (`google_ads_script`, `google_ads_click_inputs`, `google_ads_gclid`, `google_ads_navigation_tracking`).
  - `GoogleAdsConversions::fake()` test double and assertions.
